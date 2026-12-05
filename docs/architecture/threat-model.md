# Threat model

This page says who Puddle defends against, what they want, where the trust boundaries lie and how
each class of threat is met. It is a short reference: it names the attackers, the boundaries and the
accepted risks, and leaves the row-by-row list of threats and mitigations out, so the code and the
[security and secrets model](08-crosscutting-concepts.md#81-security-and-secrets-model) stay the
place that says what is built. Section 8.1 of the
[cross-cutting concepts](08-crosscutting-concepts.md#81-security-and-secrets-model) shows how the
parts fit together, and [principle 4](../principles.md#4-the-workspace-is-untrusted-and-holds-no-keys)
is the promise this page serves most.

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

The guest must not approve its own request, change a rule or reach another workspace. Puddle's own
listeners are a blocked destination class whatever the rules say, the API needs a token the guest
never sees, pending requests are immutable, and the guest never gets a writable view of Puddle's
data. A planned AI judge may only allow what is clearly safe and asks the user otherwise.

## 4. Credentials

Real credentials stay on the host. The proxy adds one on the way out, only when the request's
names agree on the bound host, and the guest holds a stand-in or nothing. Each workspace has its
own CA, held in memory for one sandbox run. Secrets never reach a log, the audit or a dump file.
Accepted: a token the guest can use through an injected Git credential reaches whatever the token
reaches, so the docs recommend fine-grained tokens, and a secret that no swap can protect, such as
a signing key, is the user's call, with a warning.

## 5. Egress

Puddle resolves a name once, classifies every address and connects only to a checked address, so
rebinding and parser tricks do not reach local destinations. The VM has no network device, and
with capture on, direct IPs are redirected to the proxy. Accepted: data sent to any allowed host,
domain fronting inside a passed-through `CONNECT`, DNS exfiltration through a wildcard the user
approved, any port on an allowed host, and a connection the guest keeps from being decrypted for a
host with no credential and no rule on method and path.

## 6. Host and VM boundary

Endpoints are owner-only with random names, and identity is the route, never something the guest
says. The CA, caches, upstream connections and default rule scope are per workspace, and the proxy
caps head size, open connections and streams. Accepted: an escape through the runtime's device
emulation (out of scope), malicious image layers unpacked on the host, and the ports other
workspaces forwarded when the host-loopback toggle is on.

## 7. Audit log

One record per connection carries the decision, the reason, the address and the bytes, never a
query. Storage is bounded without denying: the oldest records go first and a flood is merged into
one counted record. Someone who edits the store as the same user is out of scope.

## 8. Attach and repository content

Puddle runs no host-side command from repository config. A desktop attach is trusted, and
anything the guest editor server does inside the editor's own remote model is accepted. Every
window gets only the app permissions its label names, and the model requires a prompt before a
page reads the clipboard. Section 8.1 records that the clipboard default does not yet match this.
Terminal output is drawn as text, a program's clipboard write is ignored, and only `http` and
`https` links open.

## 9. Admin screen and user management

Where several users are on, the owner can make and delete accounts but sees only counts and sizes
of what they hold, never a password, and cannot sign in as another user. The admin audit records
who, whom and when, and never a credential.

## 10. Open decisions

- Whether to scrub answers that echo a stand-in's real value. This is an accepted risk for now.
- Which hosts are decrypted by default, and the wiring of the push scope.
