// SPDX-License-Identifier: MIT
//! The session, can open and manage substreams

#[cfg(not(target_family = "wasm"))]
use std::time::Instant;
use std::{
    collections::{BTreeMap, HashMap, VecDeque, hash_map::Entry},
    io,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

#[cfg(all(target_family = "wasm", not(target_os = "unknown")))]
use timer::Instant;
/// wasm-unknown-unkown brower doesn't support time get, must use browser timer instead
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
use web_time::Instant;

use futures::{
    Sink, Stream,
    channel::mpsc::{Receiver, Sender, UnboundedReceiver, UnboundedSender, channel, unbounded},
};
use log::{debug, log_enabled, trace};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::codec::Framed;

use crate::{
    StreamId,
    budget::SendBudget,
    config::Config,
    control::{Command, Control},
    error::Error,
    frame::{Flag, Flags, Frame, FrameCodec, GoAwayCode, Type},
    stream::{StreamEvent, StreamHandle, StreamState},
};

use timer::{Interval, interval};

const BUF_SHRINK_THRESHOLD: usize = u8::MAX as usize;
const TIMEOUT: Duration = Duration::from_secs(30);

/// puddle: what a frame held for a slow stream counts for: its data, or a fixed cost for a frame
/// without any (a flood of window updates must not grow the queue for free).
fn pending_weight(frame: &Frame) -> usize {
    if frame.ty() == Type::Data {
        frame.length() as usize
    } else {
        64
    }
}

/// puddle: the most stream events the session takes in one turn before it reads a frame.
const EVENTS_PER_TURN: usize = 64;

/// puddle: the frames held for one stream whose channel is full, oldest first, and what they weigh.
#[derive(Default)]
struct Backlog {
    frames: VecDeque<Frame>,
    /// The data the frames carry: a peer within the stream's window never sends more than it.
    data: usize,
    /// The sum of their `pending_weight`.
    weight: usize,
}

impl Backlog {
    fn data_of(frame: &Frame) -> usize {
        if frame.ty() == Type::Data {
            frame.length() as usize
        } else {
            0
        }
    }

    fn push_back(&mut self, frame: Frame) {
        self.data += Self::data_of(&frame);
        self.weight += pending_weight(&frame);
        self.frames.push_back(frame);
    }

    fn push_front(&mut self, frame: Frame) {
        self.data += Self::data_of(&frame);
        self.weight += pending_weight(&frame);
        self.frames.push_front(frame);
    }

    fn pop_front(&mut self) -> Option<Frame> {
        let frame = self.frames.pop_front()?;
        self.data -= Self::data_of(&frame);
        self.weight -= pending_weight(&frame);
        Some(frame)
    }
}

/// puddle: how many receive windows a session holds for streams that are not reading before it
/// stops reading its socket. A stream that does not read holds at most its own window (a peer that
/// sends more is reset); the session only stops reading when streams together hold more than this.
const PENDING_WINDOWS: usize = 4;

/// The session
pub struct Session<T> {
    // Framed low level raw stream
    framed_stream: Framed<T, FrameCodec>,

    // Got EOF from low level raw stream
    eof: bool,

    // remoteGoAway indicates the remote side does
    // not want further connections. Must be first for alignment.
    remote_go_away: bool,

    // localGoAway indicates that we should stop
    // accepting further connections. Must be first for alignment.
    local_go_away: bool,

    // nextStreamID is the next stream we should
    // send. This depends if we are a client/server.
    next_stream_id: StreamId,
    ty: SessionType,

    // config holds our configuration
    config: Config,

    // pings is used to track inflight pings
    pings: BTreeMap<u32, Instant>,
    ping_id: u32,

    // streams maps a stream id to a sender of stream,
    streams: HashMap<StreamId, Sender<Frame>>,
    // The StreamHandle not yet been polled
    pending_streams: VecDeque<StreamHandle>,
    // The buffer which will send to underlying network
    write_pending_frames: VecDeque<Frame>,
    // puddle: what the streams may still queue for the socket, and the data bytes handed to the
    // framed sink that its flush has not yet confirmed (released together once it has).
    send_budget: Arc<SendBudget>,
    unflushed: usize,
    // puddle: frames for streams whose channel was full, per stream, to distribute in order
    backlogs: HashMap<StreamId, Backlog>,
    // puddle: what each stream grants its peer now, shared with its handle, for `hold`
    grants: HashMap<StreamId, Arc<AtomicU32>>,

    // Why can unbound channel be used here?
    //
    // The only reason for the unbound channel being rejected is
    // that there is a potential memory explosion problem.
    // We just need to prove that there is no potential infinite
    // write problem here to use it safely.
    //
    // As a network library, it has two influencers, remote behavior and local behavior,
    // we discuss separately:
    //
    // remote:
    // This unbound channel cannot be used by the remote end, only for local transmission
    //
    // local:
    // Since each stream has a limit such as `send window`, when the upper limit is reached,
    // it will return to pending and can no longer send data to the channel
    //
    // The only problem is that if the stream is opened infinitely, the upper limit of the total
    // buffer will increase linearly. This behavior can be controlled by the user

    // For receive events from sub streams (for clone to new stream)
    event_sender: UnboundedSender<StreamEvent>,
    // For receive events from sub streams
    event_receiver: UnboundedReceiver<StreamEvent>,

    /// use to async open stream/close session
    control_sender: Sender<Command>,
    control_receiver: Receiver<Command>,

    keepalive: Option<Interval>,
    /// wasi use time mock to recording time changes
    /// yamux's timeout statistics are session independent
    #[cfg(all(target_family = "wasm", not(target_os = "unknown")))]
    time_mock: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl<T> Drop for Session<T> {
    fn drop(&mut self) {
        // puddle: streams parked on the send budget must fail on the closed session, not wait.
        self.send_budget.end();
    }
}

/// Session type, client or server
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum SessionType {
    /// The session is a client
    Client,
    /// The session is a server (typical low level stream is an accepted TcpStream)
    Server,
}

impl SessionType {
    /// If this is a client type (inbound connection)
    pub fn is_client(self) -> bool {
        self == SessionType::Client
    }

    /// If this is a server type (outbound connection)
    pub fn is_server(self) -> bool {
        self == SessionType::Server
    }
}

impl<T> Session<T>
where
    T: AsyncRead + AsyncWrite + Unpin,
{
    /// Create a new session from a low level stream
    pub fn new(raw_stream: T, config: Config, ty: SessionType) -> Session<T> {
        assert!(config.max_stream_window_size >= crate::config::INITIAL_STREAM_WINDOW);
        let next_stream_id = match ty {
            SessionType::Client => 1,
            SessionType::Server => 2,
        };
        let (event_sender, event_receiver) = unbounded();
        let (control_sender, control_receiver) = channel(32);
        let framed_stream = Framed::new(
            raw_stream,
            FrameCodec::default().max_frame_size(config.max_stream_window_size),
        );
        #[cfg(all(target_family = "wasm", not(target_os = "unknown")))]
        let time_mock = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let keepalive = if config.enable_keepalive {
            #[cfg(not(all(target_family = "wasm", not(target_os = "unknown"))))]
            let interval = interval(config.keepalive_interval);

            #[cfg(all(target_family = "wasm", not(target_os = "unknown")))]
            let mut interval = interval(config.keepalive_interval);
            #[cfg(all(target_family = "wasm", not(target_os = "unknown")))]
            interval.mock_instant(time_mock.clone());

            Some(interval)
        } else {
            None
        };

        Session {
            framed_stream,
            eof: false,
            remote_go_away: false,
            local_go_away: false,
            next_stream_id,
            ty,
            config,
            pings: BTreeMap::default(),
            ping_id: 0,
            streams: HashMap::default(),
            pending_streams: VecDeque::default(),
            write_pending_frames: VecDeque::default(),
            send_budget: Arc::new(SendBudget::new(config.max_send_budget)),
            unflushed: 0,
            backlogs: HashMap::default(),
            grants: HashMap::default(),
            event_sender,
            event_receiver,
            control_sender,
            control_receiver,
            keepalive,
            #[cfg(all(target_family = "wasm", not(target_os = "unknown")))]
            time_mock,
        }
    }

    /// Create a server session (typical raw_stream is an accepted TcpStream)
    pub fn new_server(raw_stream: T, config: Config) -> Session<T> {
        Self::new(raw_stream, config, SessionType::Server)
    }

    /// Create a client session
    pub fn new_client(raw_stream: T, config: Config) -> Session<T> {
        Self::new(raw_stream, config, SessionType::Client)
    }

    /// shutdown is used to close the session and all streams.
    /// Attempts to send a GoAway before closing the connection.
    pub fn shutdown(&mut self, cx: &mut Context) -> Result<(), io::Error> {
        if self.is_dead() {
            return Ok(());
        }

        // Ignore frames remaining in pending queue
        self.drop_pending_frames();
        self.send_go_away(cx)?;
        Ok(())
    }

    /// puddle: drops the frames waiting for the socket and gives back the data they held.
    fn drop_pending_frames(&mut self) {
        let data: usize = self
            .write_pending_frames
            .iter()
            .map(Backlog::data_of)
            .sum();
        self.write_pending_frames.clear();
        self.send_budget.release(data);
    }

    // Send all pending frames to remote streams
    fn flush(&mut self, cx: &mut Context) -> Result<(), io::Error> {
        if !self.backlogs.is_empty() || !self.write_pending_frames.is_empty() {
            self.send_all(cx)?;
            self.distribute_to_substream(cx)?;
        }
        Ok(())
    }

    fn is_dead(&self) -> bool {
        self.remote_go_away && self.local_go_away || self.eof
    }

    #[cfg(not(all(target_family = "wasm", not(target_os = "unknown"))))]
    fn now(&self) -> Instant {
        Instant::now()
    }

    #[cfg(all(target_family = "wasm", not(target_os = "unknown")))]
    fn now(&self) -> Instant {
        Instant::from_u64(self.time_mock.load(std::sync::atomic::Ordering::Acquire) as u64)
    }

    fn send_ping(&mut self, cx: &mut Context, ping_id: Option<u32>) -> Result<u32, io::Error> {
        let (flag, ping_id) = match ping_id {
            Some(ping_id) => (Flag::Ack, ping_id),
            None => {
                self.ping_id = self.ping_id.overflowing_add(1).0;
                (Flag::Syn, self.ping_id)
            }
        };
        let frame = Frame::new_ping(Flags::from(flag), ping_id);
        self.send_frame(cx, frame).map(|_| ping_id)
    }

    /// GoAway can be used to prevent accepting further
    /// connections. It does not close the underlying conn.
    pub fn send_go_away(&mut self, cx: &mut Context) -> Result<(), io::Error> {
        self.send_go_away_with_code(cx, GoAwayCode::Normal)
    }

    fn send_go_away_with_code(
        &mut self,
        cx: &mut Context,
        code: GoAwayCode,
    ) -> Result<(), io::Error> {
        // clear all pending write and then send go away to close session
        self.drop_pending_frames();
        let frame = Frame::new_go_away(code);
        self.send_frame(cx, frame)?;
        self.local_go_away = true;
        let mut new_timer = interval(self.config.connection_write_timeout);
        // force registration of new timer to driver
        let _ignore = Pin::new(&mut new_timer).as_mut().poll_next(cx);
        // Reuse the keepalive timer to set a time out. If remote peer does not respond
        // within the time out, consider this session as remote gone away.
        self.keepalive = Some(new_timer);
        Ok(())
    }

    /// Open a new stream to remote session
    pub fn open_stream(&mut self) -> Result<StreamHandle, Error> {
        if self.is_dead() {
            Err(Error::SessionShutdown)
        } else if self.remote_go_away {
            Err(Error::RemoteGoAway)
        } else {
            let stream = self.create_stream(None)?;
            Ok(stream)
        }
    }

    /// Return a control to async open stream/close session
    pub fn control(&self) -> Control {
        Control::new(self.control_sender.clone())
    }

    fn keep_alive(&mut self, cx: &mut Context, ping_at: Instant) -> Result<(), io::Error> {
        // If the remote peer does not follow the protocol, doesn't ack ping message,
        // there may be a memory leak, yamux does not clearly define how this should be handled.
        // According to the authoritative [spec](https://tools.ietf.org/html/rfc6455#section-5.5.2)
        // of websocket, the keep alive message **must** respond. If it is not responding,
        // it is a protocol exception and should be disconnected.
        if self
            .pings
            .iter()
            .any(|(_id, time)| ping_at.saturating_duration_since(*time) > TIMEOUT)
        {
            #[cfg(feature = "metrics")]
            metrics::counter!("yamux.ping_timeout").increment(1);
            return Err(io::ErrorKind::TimedOut.into());
        }

        let ping_id = self.send_ping(cx, None)?;
        debug!("[{:?}] sent keep_alive ping (id={:?})", self.ty, ping_id);
        self.pings.insert(ping_id, ping_at);
        Ok(())
    }

    fn create_stream(&mut self, stream_id: Option<StreamId>) -> Result<StreamHandle, Error> {
        let (stream_id, state) = match stream_id {
            Some(stream_id) => (stream_id, StreamState::SynReceived),
            None => {
                let next_id = self.next_stream_id;
                self.next_stream_id = self
                    .next_stream_id
                    .checked_add(2)
                    .ok_or(Error::StreamsExhausted)?;
                (next_id, StreamState::Init)
            }
        };
        let (frame_sender, frame_receiver) = channel(8);

        match self.streams.entry(stream_id) {
            Entry::Occupied(_) => return Err(Error::DuplicateStream),
            Entry::Vacant(entry) => entry.insert(frame_sender),
        };
        let mut stream = StreamHandle::new(
            stream_id,
            self.event_sender.clone(),
            frame_receiver,
            state,
            self.config.max_stream_window_size,
        );
        stream.set_budget(Arc::clone(&self.send_budget));
        if state == StreamState::SynReceived && self.config.hold_inbound_recv_window {
            stream.hold_recv_window();
        }
        self.grants.insert(stream_id, stream.grant());
        if let Err(err) = stream.send_window_update() {
            debug!("[{:?}] stream.send_window_update error={:?}", self.ty, err);
        }
        Ok(stream)
    }

    /// Sink `start_send` Ready -> data send to buffer
    /// Sink `start_send` NotReady -> buffer full need poll complete
    #[inline]
    fn send_all(&mut self, cx: &mut Context) -> Result<bool, io::Error> {
        while let Some(frame) = self.write_pending_frames.pop_front() {
            if self.is_dead() {
                break;
            }

            let mut sink = Pin::new(&mut self.framed_stream);

            match sink.as_mut().poll_ready(cx)? {
                Poll::Ready(()) => {
                    let data = Backlog::data_of(&frame);
                    sink.as_mut().start_send(frame)?;
                    self.unflushed += data;
                }
                Poll::Pending => {
                    debug!("[{:?}] framed_stream NotReady, frame: {:?}", self.ty, frame);
                    self.write_pending_frames.push_front(frame);

                    if self.poll_complete(cx)? {
                        return Ok(true);
                    }
                }
            }
        }
        self.poll_complete(cx)?;
        Ok(false)
    }

    /// https://docs.rs/tokio/0.1.19/tokio/prelude/trait.Sink.html
    /// Must use poll complete to ensure data send to lower-level
    ///
    /// Sink `poll_complete` Ready -> no buffer remain, flush all
    /// Sink `poll_complete` NotReady -> there is more work left to do, may wake up next poll
    fn poll_complete(&mut self, cx: &mut Context) -> Result<bool, io::Error> {
        match Pin::new(&mut self.framed_stream).poll_flush(cx) {
            Poll::Pending => Ok(true),
            Poll::Ready(res) => {
                // Everything handed to the sink has been written: the streams may queue that much more.
                self.send_budget.release(std::mem::take(&mut self.unflushed));
                res.map(|_| false)
            }
        }
    }

    fn send_frame(&mut self, cx: &mut Context, frame: Frame) -> Result<(), io::Error> {
        self.write_pending_frames.push_back(frame);
        if self.send_all(cx)? {
            debug!("[{:?}] Session::send_frame() finished", self.ty);
        }
        Ok(())
    }

    fn handle_frame(&mut self, cx: &mut Context, frame: Frame) -> Result<(), io::Error> {
        match frame.ty() {
            Type::Data | Type::WindowUpdate => {
                self.handle_stream_message(cx, frame)?;
            }
            Type::Ping => {
                self.handle_ping(cx, &frame)?;
            }
            Type::GoAway => {
                self.handle_go_away(cx, &frame)?;
            }
        }
        Ok(())
    }

    /// puddle: hands a frame to its stream, or gives it back when the stream's channel is full.
    fn deliver(&mut self, cx: &mut Context, frame: Frame) -> Result<Option<Frame>, io::Error> {
        let stream_id = frame.stream_id();
        if frame.flags().contains(Flag::Syn) {
            if self.local_go_away {
                let flags = Flags::from(Flag::Rst);
                let frame = Frame::new_window_update(flags, stream_id, 0);
                self.send_frame(cx, frame)?;
                debug!(
                    "substream({}) local go away send Reset to remote, session.ty={:?}",
                    stream_id, self.ty
                );
                // TODO: should report error?
                return Ok(None);
            }
            if self.streams.len() < self.config.max_stream_count
                && self.pending_streams.len() < self.config.accept_backlog
            {
                debug!(
                    "substream({}) accepted, session.ty={:?}",
                    stream_id, self.ty
                );
                let stream = match self.create_stream(Some(stream_id)) {
                    Ok(stream) => stream,
                    Err(_) => {
                        self.send_go_away_with_code(cx, GoAwayCode::ProtocolError)?;
                        return Ok(None);
                    }
                };
                self.pending_streams.push_back(stream);
            } else {
                // close the stream immediately
                debug!("substream({}) closed, session.ty={:?}", stream_id, self.ty);
                let mut flags = Flags::from(Flag::Ack);
                flags.add(Flag::Rst);
                let frame = Frame::new_window_update(flags, stream_id, 0);
                self.write_pending_frames.push_back(frame);
            }
        }
        let Some(frame_sender) = self.streams.get_mut(&stream_id) else {
            debug!(
                "substream({}) should exist but not, may drop by self",
                stream_id
            );
            self.refuse_abandoned(&frame);
            return Ok(None);
        };
        match frame_sender.poll_ready(cx) {
            Poll::Ready(Ok(())) => match frame_sender.try_send(frame) {
                Ok(()) => Ok(None),
                Err(err) if err.is_full() => {
                    trace!("substream({}) try_send but full", stream_id);
                    Ok(Some(err.into_inner()))
                }
                Err(err) => {
                    debug!("substream({}) try_send but failed: {}", stream_id, err);
                    self.remove_stream(stream_id);
                    self.refuse_abandoned(&err.into_inner());
                    Ok(None)
                }
            },
            Poll::Pending => {
                trace!("substream({}) poll_ready but pending", stream_id);
                Ok(Some(frame))
            }
            Poll::Ready(Err(err)) => {
                debug!("substream({}) poll_ready but failed: {}", stream_id, err);
                self.remove_stream(stream_id);
                self.refuse_abandoned(&frame);
                Ok(None)
            }
        }
    }

    /// puddle: answers data for a stream this side no longer has with a reset, as TCP answers data
    /// for a closed socket. A handle dropped after its own close (a FIN, `LocalClosing`) sends
    /// nothing, so without this the peer would go on sending into a stream nobody reads and never
    /// learn that its connection is gone. Only a frame that carries data is answered: a window
    /// update or a bare close of a stream that both sides ended is no sign of a peer still talking,
    /// a reset is never answered with a reset, and an opening frame was answered where it was refused.
    fn refuse_abandoned(&mut self, frame: &Frame) {
        let flags = frame.flags();
        if frame.ty() == Type::Data
            && frame.length() > 0
            && !flags.contains(Flag::Rst)
            && !flags.contains(Flag::Syn)
        {
            eprintln!(
                "REPRO-YAMUX {:?} substream({}) data {} after drop, reset",
                std::time::SystemTime::now(),
                frame.stream_id(),
                frame.length()
            );
            debug!(
                "substream({}) got data after it was dropped, reset, session.ty={:?}",
                frame.stream_id(),
                self.ty
            );
            self.write_pending_frames.push_back(Frame::new_window_update(
                Flags::from(Flag::Rst),
                frame.stream_id(),
                0,
            ));
        }
    }

    /// puddle: forgets a stream and the frames held for it.
    fn remove_stream(&mut self, stream_id: StreamId) -> Option<Sender<Frame>> {
        self.backlogs.remove(&stream_id);
        self.grants.remove(&stream_id);
        self.streams.remove(&stream_id)
    }

    /// puddle: what the frames held for streams weigh, by `pending_weight`.
    fn held_weight(&self) -> usize {
        self.backlogs.values().map(|b| b.weight).sum()
    }

    /// puddle: holds a frame for a stream whose channel is full, behind the frames it already holds.
    /// A stream holding more data than it grants its peer (its window, 256 KiB while the stream is
    /// held, `StreamHandle::open_recv_window`) has a peer that ignores the grant: that
    /// stream is reset and its frames dropped, and the session goes on. Only data counts against the
    /// window: a peer within it may still queue frames without data (its close, window updates)
    /// behind a full window.
    fn hold(&mut self, frame: Frame) {
        let stream_id = frame.stream_id();
        let backlog = self.backlogs.entry(stream_id).or_default();
        backlog.push_back(frame);
        let limit = self.grants.get(&stream_id).map_or(
            self.config.max_stream_window_size,
            |grant| {
                grant
                    .load(Ordering::Relaxed)
                    .min(self.config.max_stream_window_size)
            },
        ) as usize;
        if backlog.data > limit {
            debug!(
                "substream({}) holds {} bytes past its window, reset, session.ty={:?}",
                stream_id, backlog.data, self.ty
            );
            // The stream's channel is full, but a new sender has a slot of its own in it, so
            // the reader sees the reset as an error instead of a clean end of the stream.
            if let Some(sender) = self.remove_stream(stream_id) {
                let reset = Frame::new_window_update(Flags::from(Flag::Rst), stream_id, 0);
                let _ = sender.clone().try_send(reset);
            }
            let mut flags = Flags::from(Flag::Ack);
            flags.add(Flag::Rst);
            self.write_pending_frames
                .push_back(Frame::new_window_update(flags, stream_id, 0));
        }
    }

    /// puddle: moves the frames held for streams into their channels, in order, as far as each
    /// channel takes them. The work is the frames moved plus one try per stream still behind, so a
    /// slow reader with a full window held costs nothing per frame of the other streams.
    fn distribute_to_substream(&mut self, cx: &mut Context) -> Result<(), io::Error> {
        let behind: Vec<StreamId> = self.backlogs.keys().copied().collect();
        for stream_id in behind {
            while let Some(frame) = self
                .backlogs
                .get_mut(&stream_id)
                .and_then(Backlog::pop_front)
            {
                if let Some(frame) = self.deliver(cx, frame)? {
                    // Still full: back in front, where it was.
                    self.backlogs
                        .entry(stream_id)
                        .or_default()
                        .push_front(frame);
                    break;
                }
            }
            if self
                .backlogs
                .get(&stream_id)
                .is_some_and(|b| b.frames.is_empty())
            {
                self.backlogs.remove(&stream_id);
            }
        }
        Ok(())
    }

    // Send message to stream (Data/WindowUpdate)
    fn handle_stream_message(&mut self, cx: &mut Context, frame: Frame) -> Result<(), io::Error> {
        // Guarantee the order in which messages are sent: behind what the stream already holds.
        if self.backlogs.contains_key(&frame.stream_id()) {
            self.hold(frame);
        } else if let Some(frame) = self.deliver(cx, frame)? {
            self.hold(frame);
        }
        Ok(())
    }

    fn handle_ping(&mut self, cx: &mut Context, frame: &Frame) -> Result<(), io::Error> {
        let flags = frame.flags();
        if flags.contains(Flag::Syn) {
            // Send ping back
            self.send_ping(cx, Some(frame.length()))?;
        } else if flags.contains(Flag::Ack) {
            let ping_id = frame.length();
            let sent_ping_at = self.pings.remove(&ping_id);
            #[cfg(feature = "metrics")]
            if let Some(sent_at) = sent_ping_at {
                let now = self.now();
                let latency = now.saturating_duration_since(sent_at);
                metrics::histogram!("yamux.ping_latency").record(latency.as_millis() as f64);
            }
            #[cfg(not(feature = "metrics"))]
            let _ = sent_ping_at;
            // If the remote peer does not follow the protocol,
            // there may be a memory leak, so here need to discard all ping ids below the ack.
            self.pings = self.pings.split_off(&ping_id);
        } else {
            // TODO: unexpected case, send a GoAwayCode::ProtocolError ?
        }
        Ok(())
    }

    fn handle_go_away(&mut self, cx: &mut Context, frame: &Frame) -> Result<(), io::Error> {
        let mut close = || -> Result<(), io::Error> {
            self.remote_go_away = true;
            self.drop_pending_frames();
            if !self.local_go_away {
                self.send_go_away(cx)?;
            }
            Ok(())
        };
        match GoAwayCode::from(frame.length()) {
            GoAwayCode::Normal => close(),
            GoAwayCode::ProtocolError => {
                // TODO: report error
                close()
            }
            GoAwayCode::InternalError => {
                // TODO: report error
                close()
            }
        }
    }

    // Receive frames from low level stream
    fn recv_frames(&mut self, cx: &mut Context) -> Poll<Option<Result<(), io::Error>>> {
        trace!("[{:?}] poll from framed_stream", self.ty);
        match Pin::new(&mut self.framed_stream).as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(frame))) => {
                self.handle_frame(cx, frame)?;
                Poll::Ready(Some(Ok(())))
            }
            Poll::Ready(None) => {
                self.eof = true;
                Poll::Ready(None)
            }
            Poll::Pending => {
                trace!("[{:?}] poll framed_stream NotReady", self.ty);
                Poll::Pending
            }
            Poll::Ready(Some(Err(err))) => {
                debug!("[{:?}] Session recv_frames error: {:?}", self.ty, err);
                Poll::Ready(Some(Err(err)))
            }
        }
    }

    fn handle_event(&mut self, cx: &mut Context, event: StreamEvent) -> Result<(), io::Error> {
        match event {
            StreamEvent::Frame(frame) => {
                self.send_frame(cx, frame)?;
            }
            StreamEvent::Closed(stream_id) => {
                self.remove_stream(stream_id);
                if self.streams.capacity() - self.streams.len() > BUF_SHRINK_THRESHOLD {
                    self.streams.shrink_to_fit();
                }
            }
            StreamEvent::GoAway => self.send_go_away_with_code(cx, GoAwayCode::ProtocolError)?,
        }
        Ok(())
    }

    // Receive events from sub streams
    fn recv_events(&mut self, cx: &mut Context) -> Poll<Option<Result<(), io::Error>>> {
        match Pin::new(&mut self.event_receiver).as_mut().poll_next(cx) {
            Poll::Ready(Some(event)) => {
                self.handle_event(cx, event)?;
                Poll::Ready(Some(Ok(())))
            }
            Poll::Ready(None) => {
                // Since session hold one event sender,
                // the channel can not be disconnected.
                unreachable!()
            }
            Poll::Pending => Poll::Pending,
        }
    }

    /// puddle: takes the events the streams have ready, up to a bound so one busy stream cannot
    /// hold the session; true when none was left to take.
    fn drain_events(&mut self, cx: &mut Context) -> Result<bool, io::Error> {
        for _ in 0..EVENTS_PER_TURN {
            if self.recv_events(cx)?.is_pending() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn control_poll(&mut self, cx: &mut Context) -> Poll<Option<Result<(), io::Error>>> {
        match Pin::new(&mut self.control_receiver).as_mut().poll_next(cx) {
            Poll::Ready(Some(event)) => {
                match event {
                    Command::OpenStream(tx) => {
                        let _ignore = tx.send(self.open_stream());
                    }
                    Command::Shutdown(tx) => {
                        self.shutdown(cx)?;
                        let _ignore = tx.send(());
                    }
                }
                Poll::Ready(Some(Ok(())))
            }
            Poll::Ready(None) => {
                // Since session hold one event sender,
                // the channel can not be disconnected.
                unreachable!()
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl<T> Stream for Session<T>
where
    T: AsyncRead + AsyncWrite + Unpin,
{
    type Item = Result<StreamHandle, io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<Option<Self::Item>> {
        if self.is_dead() {
            debug!("yamux::Session finished because is_dead");
            return Poll::Ready(None);
        }

        if log_enabled!(log::Level::Trace)
            && !(self.write_pending_frames.is_empty() && self.backlogs.is_empty())
        {
            trace!(
                "yamux::Session write_pending_frames: {}, streams behind: {}",
                self.write_pending_frames.len(),
                self.backlogs.len()
            );
        }

        let mut keep_alive_wake = false;
        if let Some(ref mut interval) = self.keepalive {
            match Pin::new(interval).as_mut().poll_next(cx) {
                Poll::Ready(Some(_)) => {
                    keep_alive_wake = true;
                    if self.local_go_away {
                        // The remote peer has not responded to our sent go away code.
                        // Assume that remote peer has gone away and this session should be closed.
                        self.remote_go_away = true;
                    } else {
                        let now = self.now();
                        self.keep_alive(cx, now)?;
                    }
                }
                Poll::Ready(None) => {
                    debug!("yamux::Session poll keepalive interval finished");
                }
                Poll::Pending => (),
            }
        }

        let mut need_wake = false;

        for _ in 0..16 {
            if self.is_dead() {
                debug!("yamux::Session finished because is_dead, end");
                return Poll::Ready(None);
            }

            // Reset initial value
            need_wake = false;

            self.flush(cx)?;
            self.poll_complete(cx)?;

            // Open stream as soon as possible
            if let Some(stream) = self.pending_streams.pop_front() {
                debug!("yamux::Session [{:?}] A stream is ready", self.ty);
                return Poll::Ready(Some(Ok(stream)));
            }

            let mut is_pending = self.control_poll(cx)?.is_pending();
            // puddle: what the streams already wrote goes out before this side reacts to a frame
            // from the peer. A reset answering data for a stream whose handle was just dropped
            // would otherwise overtake that stream's last frames (a refusal and its close), and
            // the peer would see the reset and never the answer.
            is_pending &= self.drain_events(cx)?;
            let held = self.held_weight();
            if held < PENDING_WINDOWS * self.config.max_stream_window_size as usize {
                is_pending &= self.recv_frames(cx)?.is_pending();
            } else {
                trace!(
                    "[{:?}] skip recv_frames while held frames are backpressured: {}",
                    self.ty,
                    held
                );
            }
            is_pending &= self.drain_events(cx)?;

            if is_pending {
                break;
            } else {
                need_wake = true;
            }
        }

        if need_wake || keep_alive_wake {
            // To ensure we do not starve other tasks waiting on the executor,
            // we yield here, but immediately wake ourselves up to continue.
            cx.waker().wake_by_ref()
        }

        Poll::Pending
    }
}

mod timer {
    #[cfg(feature = "generic-timer")]
    pub use generic_time::{Interval, interval};
    #[cfg(feature = "tokio-timer")]
    pub use inter::{Interval, interval};

    #[cfg(feature = "tokio-timer")]
    mod inter {
        use futures::Stream;
        use std::{
            pin::Pin,
            task::{Context, Poll},
            time::Duration,
        };
        use tokio::time::{Instant, Interval as Inner, interval_at};

        pub struct Interval(Inner);

        impl Interval {
            fn new(period: Duration) -> Self {
                Self(interval_at(Instant::now() + period, period))
            }
        }

        impl Stream for Interval {
            type Item = ();

            fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<()>> {
                match self.0.poll_tick(cx) {
                    Poll::Ready(_) => Poll::Ready(Some(())),
                    Poll::Pending => Poll::Pending,
                }
            }

            fn size_hint(&self) -> (usize, Option<usize>) {
                (usize::MAX, None)
            }
        }

        pub fn interval(period: Duration) -> Interval {
            Interval::new(period)
        }
    }

    #[cfg(all(target_family = "wasm", not(target_os = "unknown")))]
    pub use wasm_mock::Instant;

    #[cfg(feature = "generic-timer")]
    mod generic_time {
        use futures::{Future, Stream};
        use futures_timer::Delay;
        use std::{
            pin::Pin,
            task::{Context, Poll},
            time::Duration,
        };

        pub struct Interval {
            delay: Delay,
            period: Duration,
            #[cfg(all(target_family = "wasm", not(target_os = "unknown")))]
            mock_instant: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        }

        impl Interval {
            fn new(period: Duration) -> Self {
                Self {
                    delay: Delay::new(period),
                    period,
                    #[cfg(all(target_family = "wasm", not(target_os = "unknown")))]
                    mock_instant: Default::default(),
                }
            }

            #[cfg(all(target_family = "wasm", not(target_os = "unknown")))]
            pub fn mock_instant(
                &mut self,
                mock_instant: std::sync::Arc<std::sync::atomic::AtomicUsize>,
            ) {
                self.mock_instant = mock_instant;
            }
        }

        impl Stream for Interval {
            type Item = ();

            fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<()>> {
                match Pin::new(&mut self.delay).poll(cx) {
                    Poll::Ready(_) => {
                        let dur = self.period;
                        self.delay.reset(dur);
                        #[cfg(all(target_family = "wasm", not(target_os = "unknown")))]
                        self.mock_instant.fetch_add(
                            dur.as_millis() as usize,
                            std::sync::atomic::Ordering::AcqRel,
                        );
                        Poll::Ready(Some(()))
                    }
                    Poll::Pending => Poll::Pending,
                }
            }
        }

        pub fn interval(period: Duration) -> Interval {
            assert!(period > Duration::new(0, 0), "`period` must be non-zero.");

            Interval::new(period)
        }
    }

    #[cfg(all(target_family = "wasm", not(target_os = "unknown")))]
    #[allow(dead_code)]
    mod wasm_mock {
        use std::cmp::{Eq, Ord, Ordering, PartialEq, PartialOrd};
        use std::ops::{Add, AddAssign, Sub};
        use std::time::Duration;

        #[derive(Debug, Copy, Clone)]
        pub struct Instant {
            /// mock
            inner: u64,
        }

        impl PartialEq for Instant {
            fn eq(&self, other: &Instant) -> bool {
                // Note that this will most likely only compare equal if we clone an `Instant`,
                // but that's ok.
                self.inner == other.inner
            }
        }

        impl Eq for Instant {}

        impl PartialOrd for Instant {
            fn partial_cmp(&self, other: &Instant) -> Option<Ordering> {
                self.inner.partial_cmp(&other.inner)
            }
        }

        impl Ord for Instant {
            fn cmp(&self, other: &Self) -> Ordering {
                self.inner.partial_cmp(&other.inner).unwrap()
            }
        }

        impl Instant {
            pub const fn from_u64(val: u64) -> Self {
                Instant { inner: val }
            }

            pub fn duration_since(&self, earlier: Instant) -> Duration {
                *self - earlier
            }

            pub fn saturating_duration_since(&self, earlier: Instant) -> Duration {
                *self - earlier
            }
        }

        impl Add<Duration> for Instant {
            type Output = Instant;

            fn add(self, other: Duration) -> Instant {
                let new_val = self.inner + other.as_millis() as u64;
                Instant { inner: new_val }
            }
        }

        impl Sub<Duration> for Instant {
            type Output = Instant;

            fn sub(self, other: Duration) -> Instant {
                let new_val = self
                    .inner
                    .checked_sub(other.as_millis() as u64)
                    .unwrap_or_default();
                Instant { inner: new_val }
            }
        }

        impl Sub<Instant> for Instant {
            type Output = Duration;

            fn sub(self, other: Instant) -> Duration {
                let ms = self.inner.checked_sub(other.inner).unwrap_or_default();
                Duration::from_millis(ms)
            }
        }

        impl AddAssign<Duration> for Instant {
            fn add_assign(&mut self, rhs: Duration) {
                *self = *self + rhs;
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn rt() -> &'static tokio::runtime::Runtime {
    static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Runtime::new().unwrap())
}

#[cfg(test)]
mod test {
    use super::{Session, rt};
    use crate::{
        config::Config,
        frame::{Flag, Flags, Frame, FrameCodec, GoAwayCode, Type},
    };
    use futures::{
        SinkExt, Stream, StreamExt,
        channel::mpsc::{Receiver, Sender, channel},
        stream::FusedStream,
        task::noop_waker_ref,
    };
    use std::{
        io,
        pin::Pin,
        task::{Context, Poll},
        time::Duration,
    };
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
    use tokio_util::codec::Framed;

    struct MockSocket {
        sender: Sender<Vec<u8>>,
        receiver: Receiver<Vec<u8>>,
        read_buffer: Vec<u8>,
    }

    impl MockSocket {
        fn new() -> (Self, Self) {
            let (tx, rx) = channel(25);
            let (tx_1, rx_1) = channel(25);

            (
                MockSocket {
                    sender: tx,
                    receiver: rx_1,
                    read_buffer: Default::default(),
                },
                MockSocket {
                    sender: tx_1,
                    receiver: rx,
                    read_buffer: Default::default(),
                },
            )
        }
    }

    impl AsyncRead for MockSocket {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            loop {
                if self.receiver.is_terminated() {
                    break;
                }
                match Pin::new(&mut self.receiver).poll_next(cx) {
                    Poll::Ready(Some(data)) => self.read_buffer.extend(data),
                    Poll::Ready(None) => {
                        return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
                    }
                    Poll::Pending => break,
                }
            }

            let n = ::std::cmp::min(buf.remaining(), self.read_buffer.len());

            if n == 0 {
                Poll::Pending
            } else {
                buf.put_slice(&self.read_buffer[..n]);
                self.read_buffer.drain(..n);
                Poll::Ready(Ok(()))
            }
        }
    }

    impl AsyncWrite for MockSocket {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            match self.sender.poll_ready(cx) {
                Poll::Ready(Ok(())) => match self.sender.try_send(buf.to_vec()) {
                    Ok(_) => Poll::Ready(Ok(buf.len())),
                    Err(e) => {
                        if e.is_full() {
                            Poll::Pending
                        } else {
                            Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()))
                        }
                    }
                },
                Poll::Pending => Poll::Pending,
                Poll::Ready(Err(_)) => Poll::Ready(Err(io::ErrorKind::BrokenPipe.into())),
            }
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(mut self: Pin<&mut Self>, _cx: &mut Context) -> Poll<io::Result<()>> {
            self.receiver.close();
            self.sender.close_channel();
            Poll::Ready(Ok(()))
        }
    }

    // after TIMEOUT time, will finished
    #[test]
    fn test_keepalive_should_work_on_no_communication_scenario() {
        let rt = rt();

        rt.block_on(async {
            let (remote, local) = MockSocket::new();
            let config = Config {
                enable_keepalive: true,
                keepalive_interval: Duration::from_millis(100),
                connection_write_timeout: Duration::from_secs(1),
                ..Default::default()
            };

            let mut session = Session::new_server(local, config);
            tokio::spawn(async move {
                let mut client = Framed::new(
                    remote,
                    FrameCodec::default().max_frame_size(config.max_stream_window_size),
                );
                loop {
                    client.next().await;
                }
            });
            loop {
                match session.next().await {
                    Some(Ok(mut stream)) => {
                        tokio::spawn(async move {
                            let mut buf = [0; 100];
                            let _ignore = stream.read(&mut buf).await;
                        });
                    }
                    Some(Err(err)) => {
                        if err.kind() == io::ErrorKind::TimedOut {
                            // This is expected, since we are not sending any data
                            break;
                        }
                    }
                    None => {
                        // Session closed
                        unreachable!();
                    }
                }
            }
        })
    }

    #[test]
    fn test_open_exist_stream() {
        let rt = rt();

        rt.block_on(async {
            let (remote, local) = MockSocket::new();
            let config = Config {
                enable_keepalive: false,
                ..Default::default()
            };

            let mut session = Session::new_server(local, config);

            tokio::spawn(async move {
                while let Some(Ok(mut stream)) = session.next().await {
                    tokio::spawn(async move {
                        let mut buf = [0; 100];
                        let _ignore = stream.read(&mut buf).await;
                    });
                }
            });

            let mut client = Framed::new(
                remote,
                FrameCodec::default().max_frame_size(config.max_stream_window_size),
            );

            let next_stream_id = 3;
            // open stream
            let frame = Frame::new_window_update(Flags::from(Flag::Syn), next_stream_id, 0);
            client.send(frame).await.unwrap();
            // stream window respond
            assert_eq!(
                Frame::new_window_update(Flags::from(Flag::Ack), next_stream_id, 0),
                client.next().await.unwrap().unwrap()
            );

            // open stream with duplicate stream id
            let frame = Frame::new_window_update(Flags::from(Flag::Syn), next_stream_id, 0);
            client.send(frame).await.unwrap();

            // get go away with protocol error
            let go_away = client.next().await.unwrap().unwrap();

            assert_eq!(go_away.ty(), Type::GoAway);
            assert_eq!(
                GoAwayCode::from(go_away.length()),
                GoAwayCode::ProtocolError
            )
        })
    }

    // issue: https://github.com/nervosnetwork/tentacle/issues/259
    // The reason for the problem is that when the session is closed,
    // all stream states are not set to `RemoteClosed`
    //
    // This test can simulate a stuck state. If it is not set,
    // the test will remain stuck and cannot be finished.
    #[test]
    fn test_close_session_on_stream_opened() {
        let rt = rt();

        rt.block_on(async {
            let (remote, local) = MockSocket::new();
            let config = Config::default();

            let mut session = Session::new_server(local, config);

            tokio::spawn(async move {
                while let Some(Ok(mut stream)) = session.next().await {
                    tokio::spawn(async move {
                        let mut buf = [0; 100];
                        let _ignore = stream.read(&mut buf).await;
                    });
                }
            });

            let mut client = Session::new_client(remote, config);

            let mut control = client.control();

            let mut stream = client.open_stream().unwrap();

            tokio::spawn(async move {
                loop {
                    match client.next().await {
                        Some(Ok(_)) => (),
                        Some(Err(_)) => {
                            break;
                        }
                        None => {
                            break;
                        }
                    }
                }
            });
            tokio::spawn(async move {
                control.close().await;
            });
            let mut buf = [0; 100];
            let _ignore = stream.read(&mut buf).await;
        })
    }

    #[test]
    fn test_open_too_many_stream() {
        let rt = rt();

        rt.block_on(async {
            let (remote, local) = MockSocket::new();
            let config = Config {
                enable_keepalive: false,
                max_stream_count: 1,
                ..Default::default()
            };

            let mut session = Session::new_server(local, config);

            tokio::spawn(async move {
                while let Some(Ok(mut stream)) = session.next().await {
                    tokio::spawn(async move {
                        let mut buf = [0; 100];
                        let _ignore = stream.read(&mut buf).await;
                    });
                }
            });

            let mut client = Framed::new(
                remote,
                FrameCodec::default().max_frame_size(config.max_stream_window_size),
            );

            let next_stream_id = 3;
            // open stream
            let frame = Frame::new_window_update(Flags::from(Flag::Syn), next_stream_id, 0);
            client.send(frame).await.unwrap();
            // stream window respond
            assert_eq!(
                Frame::new_window_update(Flags::from(Flag::Ack), next_stream_id, 0),
                client.next().await.unwrap().unwrap()
            );

            let frame = Frame::new_window_update(Flags::from(Flag::Syn), next_stream_id + 2, 0);
            client.send(frame).await.unwrap();

            // get reset msg
            let reset_msg = client.next().await.unwrap().unwrap();

            assert_eq!(reset_msg.ty(), Type::WindowUpdate);
            assert!(!reset_msg.flags().contains(Flag::Syn));
            assert!(reset_msg.flags().contains(Flag::Ack));
            assert!(reset_msg.flags().contains(Flag::Rst));
            assert_eq!(reset_msg.stream_id(), 5)
        });
    }

    #[test]
    fn test_backpressure_read_pending_frames() {
        let rt = rt();

        rt.block_on(async {
            let (remote, local) = MockSocket::new();
            let config = Config {
                enable_keepalive: false,
                ..Default::default()
            };
            let mut session = Session::new_server(local, config);
            let mut cx = Context::from_waker(noop_waker_ref());

            let stream_id = 3;
            let (mut frame_sender, _frame_receiver) = channel(1);
            // puddle: fill the channel (a futures channel takes its buffer plus one slot per
            // sender), so the frame in the backlog cannot move into it and stays behind.
            while frame_sender
                .try_send(Frame::new_data(
                    Flags::from(Flag::Ack),
                    stream_id,
                    bytes::BytesMut::from(&[0][..]),
                ))
                .is_ok()
            {}
            session.streams.insert(stream_id, frame_sender);
            session
                .backlogs
                .entry(stream_id)
                .or_default()
                .push_back(Frame::new_data(
                    Flags::from(Flag::Ack),
                    stream_id,
                    bytes::BytesMut::from(&[1][..]),
                ));

            assert_eq!(session.backlogs[&stream_id].frames.len(), 1);

            let mut client = Framed::new(
                remote,
                FrameCodec::default().max_frame_size(config.max_stream_window_size),
            );
            let frame = Frame::new_data(
                Flags::from(Flag::Ack),
                stream_id,
                bytes::BytesMut::from(&[2][..]),
            );
            client.send(frame).await.unwrap();

            assert!(Pin::new(&mut session).poll_next(&mut cx).is_pending());
            // puddle: the session keeps reading while the streams that do not read hold less than
            // PENDING_WINDOWS windows, so one slow stream does not stop the others.
            assert_eq!(session.backlogs[&stream_id].frames.len(), 2);
        });
    }

    #[test]
    fn test_remote_does_not_respond_go_away() {
        let rt = rt();

        rt.block_on(async {
            let (_remote, local) = MockSocket::new();
            let config = Config {
                enable_keepalive: false,
                connection_write_timeout: Duration::from_secs(1),
                ..Default::default()
            };

            let mut session = Session::new_server(local, config);

            let mut control = session.control();
            tokio::spawn(async move {
                let _ignore = control.close().await;
            });

            // The purpose of this test is to ensure that if the remote does not respond to the
            // go away message, it must be able to actively disconnect the session instead of hanging.
            // So, if the test fails to exit, it means there has a problem
            while let Some(Ok(mut stream)) = session.next().await {
                tokio::spawn(async move {
                    let mut buf = [0; 100];
                    let _ignore = stream.read(&mut buf).await;
                });
            }
        });
    }

    #[test]
    fn test_dynamically_config_the_window_size() {
        let rt = rt();
        rt.block_on(async {
            let (remote, local) = MockSocket::new();

            // puddle: a peer's window update lifts the send window only up to this side's own
            // `max_stream_window_size`, so the server needs the 1 MiB as well to send 1 MiB, and then its own receive window is 1 MiB too.
            let config = Config {
                max_stream_window_size: 1024 * 1024,
                ..Default::default()
            };

            let mut session = Session::new_server(local, config);

            tokio::spawn(async move {
                while let Some(Ok(mut stream)) = session.next().await {
                    tokio::spawn(async move {
                        let _ignore = stream.read_exact(&mut [0]).await;
                        assert!(stream.send_window() == 1024 * 1024);
                        assert!(stream.recv_window() == 1024 * 1024 - 1);
                        let mut buf = vec![1; 1024 * 1024];
                        let _ignore = stream.write_all(&buf).await;
                        let _ignore = stream.read(&mut buf).await;
                    });
                }
            });

            let config = Config {
                max_stream_window_size: 1024 * 1024,
                ..Default::default()
            };

            let mut client = Session::new_client(remote, config);

            let mut control = client.control();

            let mut stream = client.open_stream().unwrap();

            tokio::spawn(async move {
                loop {
                    match client.next().await {
                        Some(Ok(_)) => (),
                        Some(Err(_)) => {
                            break;
                        }
                        None => {
                            break;
                        }
                    }
                }
            });

            let _ignore = stream.write_all(&[1]).await;
            assert!(stream.send_window() == 256 * 1024 - 1);
            assert!(stream.recv_window() == 1024 * 1024);
            let mut buf = vec![0; 1024 * 1024];
            let _ignore = stream.read_exact(&mut buf).await;

            tokio::spawn(async move {
                control.close().await;
            });

            assert_eq!(vec![1; 1024 * 1024], buf)
        })
    }

    #[test]
    fn test_only_write_on_stream() {
        let rt = rt();
        rt.block_on(async {
            let (remote, local) = MockSocket::new();

            // puddle: a peer's window update lifts the send window only up to this side's own
            // `max_stream_window_size`, so the server needs the 1 MiB as well to send 1 MiB, and then its own receive window is 1 MiB too.
            let config = Config {
                max_stream_window_size: 1024 * 1024,
                ..Default::default()
            };

            let mut session = Session::new_server(local, config);

            tokio::spawn(async move {
                while let Some(Ok(mut stream)) = session.next().await {
                    tokio::spawn(async move {
                        let _ignore = stream.read_exact(&mut [0]).await;
                        assert!(stream.send_window() == 1024 * 1024);
                        assert!(stream.recv_window() == 1024 * 1024 - 1);
                        let buf = vec![1; 2 * 1024 * 1024];
                        // https://github.com/driftluo/tentacle/issues/33
                        // it will stuck here forever, because the stream is only for write and can't read the window update frame
                        let _ignore = stream.write_all(&buf).await;
                    });
                }
            });

            let config = Config {
                max_stream_window_size: 1024 * 1024,
                ..Default::default()
            };

            let mut client = Session::new_client(remote, config);

            let mut control = client.control();

            let mut stream = client.open_stream().unwrap();

            tokio::spawn(async move {
                loop {
                    match client.next().await {
                        Some(Ok(_)) => (),
                        Some(Err(_)) => {
                            break;
                        }
                        None => {
                            break;
                        }
                    }
                }
            });

            let _ignore = stream.write_all(&[1]).await;
            assert!(stream.send_window() == 256 * 1024 - 1);
            assert!(stream.recv_window() == 1024 * 1024);
            let mut buf = vec![0; 2 * 1024 * 1024];
            let _ignore = stream.read_exact(&mut buf).await;

            tokio::spawn(async move {
                control.close().await;
            });

            assert_eq!(vec![1; 2 * 1024 * 1024], buf)
        })
    }
}
