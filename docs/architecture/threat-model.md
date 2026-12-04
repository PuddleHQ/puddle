# Threat model

This page says who Puddle defends against, what they want, where the trust boundaries lie and how
each class of threat is met. It is the short public form. Section 8.1 of the
[cross-cutting concepts](08-crosscutting-concepts.md#81-security-and-secrets-model) shows how the
parts fit together, and [principle 4](../principles.md#4-the-workspace-is-untrusted-and-holds-no-keys)
is the promise this page serves most.

Threat ids such as `AP-1`, `CR-3`, `EG-4` and `HO-6`, and hostile-guest case ids such as `HG-21`,
are stable. Code, tests and other pages cite them. A threat that has no test of its own is marked
as accepted or planned in its row.

## 1. Scope, assets and attackers

**The primary attacker is whatever runs in the workspace, as root.** A prompt-injected agent or a
dependency's install script owns everything inside the VM, including the agent process, the trust
store, the editor server and nested containers. Sessions run as the non-root `agent` user, but that
user has passwordless `sudo`, so the model still assumes root in the guest. The VM boundary and
Puddle's host side count. The host side is the proxy, the route, the API and the files and
listeners Puddle exposes. A wrong allow is far worse than a wrong refusal.

**The model holds while no desktop editor is attached.** Attaching a desktop editor over SSH makes
the workspace trusted, because its remote side can reach the user's editor secrets and run commands
on the host. Puddle says so plainly. The browser editor is the isolated way to work with an
untrusted workspace, and it opens its folder as trusted because the guest is the boundary there.

| Asset | Why it matters |
| --- | --- |
| The user's credentials, such as Git host tokens and secrets the user gives Puddle | They read and push everywhere the token reaches. The promise is that they never enter the VM |
| The host, meaning the user's files, processes and session | A VM escape or host code execution is full compromise, credentials included |
| The company network, the local network, cloud metadata and host loopback services | The local-destination toggles keep a workspace off these unless the user opts in |
| Other workspaces, meaning their code, rules, credentials and forwarded ports | One poisoned repository must not reach another workspace |
| Approval integrity, meaning rules, pending requests, bindings and toggles | If the guest can change them, every other control is void |
| The audit log | It must be complete, unforgeable from the guest and free of secrets |
| Each workspace's CA key | Whoever holds it can impersonate bound hosts to that guest |

| Attacker | Can | Wants |
| --- | --- | --- |
| Code in the guest, as root. This is the primary attacker | Use raw sockets and vsock, replace the agent, edit the trust store, flood, write any bytes to the proxy and choose every string Puddle shows | Credentials, local networks, other workspaces, self-approval, a hidden trail, an exhausted host |
| Malicious repository content | Becomes the attacker above once a tool runs it, and tries host-side vectors through repository config | The same, plus host execution |
| Another local user, or a web page in the user's browser | Open pipes and loopback ports, `fetch` to `127.0.0.1` and rebind DNS | Act as a workspace, approve requests, read the audit |
| A network attacker | Spoof DNS and sit on the path between the host and an upstream | Credentials sent to it, Puddle's listeners |
| A malicious or compromised upstream, meaning an allowed host | Send redirects, huge heads, slow responses and bad TLS | Credentials across hosts, proxy denial of service, parser bugs |

**Out of scope** is malware already running as the same user on the host, which can read the
user's token stores without Puddle, and an escape from the VM through the microVM runtime itself.
Puddle relies on the VM boundary and the operating system's user isolation. Hardening against a
runtime escape is revisited before version 1.

**Memory hardening is for dumps and swap, not for a same-user attacker.** Keeping the host's secret
memory out of core dumps, crash reports and swap stops a secret leaving the process by those
routes. It does not stop code running as the same user, which can read the process's memory
directly and so falls under the out-of-scope line above.

## 2. Trust boundaries

| Boundary | Crossed by | Held by |
| --- | --- | --- |
| Guest to vsock | Every guest connection | The VM has no network device. Only Puddle's vsock routes exist |
| The VM boundary | Device emulation | The microVM runtime, which is out of scope |
| Route to Puddle | The agent's streams | An owner-only endpoint per workspace. The route is the workspace's identity |
| Local machine to Puddle's listeners | Other users, web pages and the guest | The API binds `127.0.0.1` and checks a token, `Host` and `Origin`. Puddle's own endpoints are blocked from every guest |
| Puddle to the network | Upstream connections | Verified TLS with the platform verifier plus corporate roots, and the destination guard |
| Host editor and guest editor server | Attach | A desktop attach is trusted. The browser editor is isolated |

## 3. Approval integrity

| Id | Threat | Mitigation |
| --- | --- | --- |
| AP-1 | The guest approves its own request through Puddle's API, for example through `127.1`, `[::1]` or a public name that resolves to `127.0.0.1` | Puddle's own listeners are a destination class blocked whatever the toggles and rules say, checked on the resolved address. The API needs a token the guest never sees |
| AP-2 | The API is reached by another local user or a web page, through CSRF or DNS rebinding | The API binds `127.0.0.1` only. `Host` must be its own and `Origin` is checked. A `null` origin is refused and there is no CORS. The bearer token comes from an owner-only file and is compared in constant time |
| AP-3 | Approval confusion through homographs, very long names or control characters | One strict normal form, and anything else is refused. The UI draws guest strings as text and groups by registrable domain |
| AP-4 | One approval opens every workspace | The one-click allow covers this workspace and the exact host. Global and wildcard rules are an explicit choice |
| AP-5 | A pending request changes between showing and approving | Pending rows are immutable and ids are never reused |
| AP-6 | Inbox flooding buries the real request | A request is never refused for volume. There is one pending row per workspace, host and port, requests are grouped by registrable domain, and the open rows and the waiting records are bounded so real history stays |
| AP-7 | The guest writes its own rules through a mount | Puddle's data folder is never mounted. Every file mount comes from one read-only guest share that holds only files meant for guests. The runtime adds writable shares of its own, which this row does not cover |
| AP-8 | A future AI judge is talked into allowing | Planned. Automated help may only allow what is clearly safe, and where it would say no, the user is asked |
| AP-9 | Remote serving, an opt-in start-up option, widens who can reach the API | The option is set only where Puddle is started, never through the API. `Host` and `Origin` gain only the exact configured public names. The install token works only for a loopback `Host`. A request with an `Origin` must send `Sec-Fetch-Site` as same-origin or not at all. The front's ports and the public names are blocked for guests |
| AP-10 | The network listener for a reverse proxy on another machine is reached by something else, or sniffed | It binds one chosen interface and checks the peer address against the allowed-proxy list before any TLS bytes are read. It speaks TLS only, refuses loopback names and refuses to start without a proxy in the list |

## 4. Credentials

| Id | Threat | Mitigation |
| --- | --- | --- |
| CR-1 | The secret is read in the guest, from the environment, a file or a credential helper | The proxy adds the credential on the way out. The guest holds a stand-in or nothing, and the boot hook writes no credential helper |
| CR-2 | A desktop editor hands the guest the user's tokens | A desktop attach makes the workspace trusted and Puddle says so. Direct SSH is a per-workspace switch and is off by default. Only a client on the host computer can make the host open a desktop editor |
| CR-3 | A credential is sent to the wrong host, through disagreeing SNI, `Host` and `CONNECT` names, an IP literal, plain HTTP or a redirect | Puddle injects only when the three names agree on the bound host, and never on literals or plain HTTP. Redirects are passed on and never followed. A credential is added only when the request carries no `Authorization` of its own |
| CR-4 | Request smuggling on a terminated connection | Every request is parsed and re-serialised, ambiguous framing is refused, and each client connection gets its own upstream connection, never pooled across workspaces |
| CR-5 | The guest reads every repository the token can read | Accepted. An injected Git credential may read what the token reads, and the docs recommend fine-grained tokens. A Git push goes only to a repository on the workspace's list. The list does not cover a host's REST API, so a token the guest holds can still change repositories through it |
| CR-6 | Push-path tricks reach an unbound repository, such as `..`, `%2F`, `//` or case changes | The path is read in one canonical spelling, the way the Git host reads it. Any other spelling that could be a Git request is refused |
| CR-7 | Upstream TLS is not validated, so a network attacker gets the credential | The platform verifier plus corporate roots decide, on the host's clock. There is no switch to turn this off |
| CR-8 | A CA key is stolen or shared | There is one CA per workspace, generated in memory at every sandbox start and dropped when it stops. It is never exported and never in a host store. The decrypt set and the checks before a leaf is issued are the limit, because the CA carries no name constraint. A leaked key could impersonate any name to that one workspace, and it never leaves memory |
| CR-9 | Secrets in logs, errors, the audit or dump files | Header values and secrets are never logged and are redacted in debug output, and tests use canary values. The host sets itself non-dumpable on Linux and excludes its executables from Windows error reporting |
| CR-10 | A credential source that runs an arbitrary command becomes host code execution through the API | A source is one of a closed set with validated arguments, and there is no command-line variant. Puddle runs external tools with a fixed argument list and no shell |
| CR-11 | SSH to a Git host is read differently by Puddle and the host, so a command, path or channel reaches something the table refuses | Puddle ends SSH for every known Git host itself. A command is one of two services with one argument, read into the same spelling as the HTTPS paths. Forwards, terminals, subsystems and agent requests are refused, and the guest gets no key, token or signature it could replay |
| CR-12 | Puddle holds the user's AI and GitHub login tokens, so its credential store and logs become a target | The real tokens live only in the install's secret store, one entry per workspace, profile and role, and never in the database, a log line, an event, a response or the audit. The workspace holds a stand-in that is worthless outside the profile's hosts and outside its own route |
| CR-13 | Token-endpoint parsing and echoing hosts make a swap wrong, leak a real token or fail silently | The swapped field is named by the profile and matched exactly. Bodies are parsed by content type within limits. A tunnel to a token endpoint that Puddle does not decrypt is ended. A host that echoes request headers can hand a real value back, which is accepted, and whether to scrub answers is open |
| CR-14 | A secret in a query parameter or path leaks where URLs are kept | The guest only has the stand-in in its URL. Puddle's record keeps no query and shows a label in place of a stand-in. An echo in an answer body is the accepted risk of CR-13 |
| CR-15 | A user stores a secret no swap can protect, such as a signing key, and believes it is hidden | The secret editor shows a static warning. Such a secret is accepted, and its tool fails at the server until the user gives the workspace the real value |
| CR-16 | The filtered SSH agent for other hosts becomes a signing oracle | The filter signs only requests bound to a key exchange Puddle saw on this workspace's own connection, never for a Git host's key and never a commit or file signature. It is off by default and the first use of each key is a question for the user |
| CR-17 to CR-20 | The file vault of a headless Linux host, covering a stolen disk, a leaked key file, a downgrade to a weaker store and Puddle's own crypto | Planned. The vault is AES-256-GCM in one file outside backups, its key is sealed by the host or kept in an owner-only file outside the data folder, and a start refuses a mismatch instead of making a new key |

## 5. Egress

| Id | Threat | Mitigation |
| --- | --- | --- |
| EG-1 | A local destination reached through name resolution or DNS rebinding | Resolve once, classify every address and connect only to a checked address. A block names its toggle |
| EG-2 | Parser confusion through userinfo, zone ids, non-canonical numbers or control characters | A strict parser refuses non-canonical numbers |
| EG-3 | A host switch on a plain-HTTP keep-alive connection | A plain-HTTP request is forwarded once, with `Host` rewritten to the checked target |
| EG-4 | Bypassing the proxy through a direct IP, UDP, DNS or other vsock ports | The VM has no network device and only Puddle's routes exist. With capture on, direct IPs are redirected to the proxy, non-DNS UDP and IPv6 are refused, and a guest that deletes the rules gets them back within about half a second |
| EG-5 | The company proxy resolves names, so an intranet name reaches the network with the toggle off | A name the host can resolve is checked first. Only a name the host cannot resolve goes to the company proxy by name. The remaining risk is accepted |
| EG-6 | Any port on an allowed host | Accepted. The port is in the audit and the request |
| EG-7 | The capture front door, through stand-in addresses or a missing SNI | Every decision is on the name the proxy is asked for. A name nothing allows is never looked up, so DNS cannot carry data for it |
| EG-8 | Accepted residuals | Data sent to any allowed host, domain fronting inside a passed-through `CONNECT`, and DNS exfiltration through a wildcard the user approved |
| EG-9 | The guest keeps its own connections from being decrypted for a host that has no credential and no rule on method and path | Accepted. Decrypting every host gives visibility over a cooperative guest and is not a control over a hostile one. A host with a credential or such a rule is decrypted whatever the guest claims |

## 6. Host and VM boundary

| Id | Threat | Mitigation |
| --- | --- | --- |
| HO-1 | Another user opens a workspace's route or SSH endpoint | An owner-only access list on Windows, or `0600` in an owner-only folder. Remote clients are refused |
| HO-2 | A process creates the endpoint name first | A random 128-bit name, a first-instance flag and a refusal of an existing name, with endpoints bound before the VM boots |
| HO-3 | The guest claims to be another workspace | Identity is the route. Nothing guest-supplied counts |
| HO-4 | One workspace affects another through shared state | The CA, leaf cache, upstream connections and default rule scope are all per workspace |
| HO-5 | The host-loopback toggle exposes ports other workspaces forwarded | Accepted as the toggle's consequence, and the toggle's help says so |
| HO-6 | Writable shared host mounts let one guest tamper with what others boot | Read-only mounts from the one guest share. The runtime keeps a writable share of its own, which this row does not cover |
| HO-7 | Proxy resource exhaustion through huge heads, many streams or slow clients | A head size cap and head timeout, caps on open connections and streams per workspace, and idle limits that do not need the guest's cooperation |
| HO-8 | VM escape through the runtime's device emulation | Out of scope. The runtime is pinned exactly, and the guest kernels are built without `/dev/mem` |
| HO-9 | Malicious image layers unpacked on the host | Accepted. The trust boundary is the workspace's image. The default images are pinned by digest |
| HO-10 | Loopback listeners reachable by others | SSH goes over an owner-only endpoint and not TCP. The pull proxy needs a per-run token kept out of the environment. Puddle's endpoints are blocked from guests |
| HO-11 | The workspace edits its own start-up configuration | The boot hook rewrites Puddle's files from host copies at every boot and says which ones held something else. The shell-init file is mounted read-only and checked at every start |
| HO-12 | Guest kernel attack surface | Unprivileged BPF is off and re-applied at every boot |

## 7. Audit log

| Id | Threat | Mitigation |
| --- | --- | --- |
| AU-1 | Log injection through names or request lines | Structured storage. Filter text is data, never SQL or a pattern, and the UI draws it as text |
| AU-2 | Audit flooding fills the disk | Storage is bounded without denying. A size cap and a sweeper delete the oldest records first, and a flood's records are merged into one counted record so real history stays |
| AU-3 | An incomplete audit | One record per connection, with the decision, the reason, the rule or request, the address connected to and the bytes. Method and path are kept where readable, and never the query. A flood's records are merged, so not every connection has its own record |
| AU-4 | The same user edits the store | Out of scope |

## 8. Attach and repository content

| Id | Threat | Mitigation |
| --- | --- | --- |
| ID-1 | The guest editor server drives the host UI, through open URLs or forwarded ports | Accepted. This stays inside the editor's own remote model, and forwarding binds to host loopback only |
| ID-2 | Repository config runs commands on the host | Puddle runs no host-side command from repository config |
| ID-3 | A browser editor page reaches the desktop app's commands | Every window gets only the app permissions its label names, the editor's windows get none, developer tools are off and the model requires a prompt before a page reads the clipboard. Section 8.1 records that the clipboard default does not yet match this |
| ID-4 | Workspace output in the terminal screen drives the main window, which holds the API token | Designed. The bytes reach the page only through a terminal emulator that draws text and never markup. A program's clipboard write is ignored, and only `http` and `https` links open, in the default browser |

## 9. Admin screen and user management

Where several users are on, the owner can make and delete accounts. The design rule is that the
owner has power over accounts and not over what they hold. The admin routes return counts and sizes
only, the owner never sees or sets a password, an invite secret stays in the URL fragment and works
once, there is no way to sign in as another user, and a delete needs the typed name and is finished
by a background reaper after a crash. The admin audit records who, whom and when, and never a
credential.

## 10. Open decisions

- Whether to scrub answers that echo a stand-in's real value. This is an accepted risk for now.
- Which hosts are decrypted by default, and the wiring of the push scope. The rows that name them
  say what holds today.
