# xgameruntime (Rust)

Rust implementation of the Windows x64 `xgameruntime.dll` interface used by
Minecraft Bedrock under Wine/Proton on Linux. It is a sibling workspace to
BLoader and BMCBL and provides the in-game runtime that BLoader hands the
launcher's session to.

## Components

- `src/transport.rs`: validates a one-way credential frame received over the
  child process's anonymous stdin pipe (`BMCBLXU2`, v2) for direct Wine smoke
  tests, or accepts the already validated payload forwarded by BLoader through
  `XGameRuntimeSetHostSession` (the normal UMU/Proton launch path).
- `src/session.rs`: parses the launcher's managed Xbox pre-authentication
  document (the same format used by the Windows GDK path), including the
  profile, gamertag variants, privileges, gamer picture, licensing tokens and
  the achievements XSTS token, and retains the launcher-delivered
  user/device/title refresh material in memory so title-scoped XSTS tokens can
  be renewed without writing credentials to disk.
- `src/xuser.rs`, `src/lifecycle.rs`, `src/token.rs`: XUser COM interfaces,
  user state and change events, sign-out deferrals, `XUserSignOutAsync`,
  process-exit lifecycle cleanup, and `XUserGetTokenAndSignature` with P-256
  request signing and on-demand XSTS refresh. There is one local user: the
  same handle serves the offline local player (XUID
  `{00090000-0000-0000-0001}`, gamertag = OS user name, adult, all privileges)
  until a hosted session arrives, then that account; lookups and comparisons
  keep working across the switch. `XUserGetState` reports `SignedIn` for it
  until a sign-out starts; `XUserGetId`/`XUserGetGamertag` (all four
  components)/`XUserGetAgeGroup`/`XUserCheckPrivilege` cover both identities.
  The `RtlExitUserProcess` hook is
  installed through a near relay patch without suspending every process
  thread, avoiding Wine startup deadlocks. Crash-time presence cleanup hooks
  wrap `kernelbase!UnhandledExceptionFilter` and
  `kernelbase!RaiseFailFastException` lazily once the title registers for user
  events or publishes presence, clearing the Xbox Live presence record even
  when the process crashes without a normal exit. Signing policies cover the
  endpoint-specific policy versions and body limits from Xbox title metadata
  (including the default `*.xboxlive.com` policy v1 contract). Replacing the
  host session (account switch or renewed credentials) signs the old account
  out, clears its Xbox Live presence before its credentials go away and
  notifies subscribers that the user signed in again.
- `src/profile_watch.rs`: keeps the signed-in account's live state. Ten seconds
  after sign-in and then every minute it reads the profile from
  `profile.xboxlive.com` with a signed request; when the gamertag or gamer
  picture changes it updates the data returned by `XUserGetGamertag` /
  `XUserGetGamerPictureAsync` and dispatches `XUserChangeEvent_Gamertag` /
  `XUserChangeEvent_GamerPicture` to registered title callbacks. The baseline
  is reset on an account switch.
- `src/refresh.rs`, `src/network.rs`: renewal of title-scoped Xbox Live tokens
  for every relying party the title signs for (not only `http://xboxlive.com`):
  a token inside a 120 s margin is renewed through the same title-scoped XSTS
  chain from the launcher's in-memory refresh material before it expires, a
  failed renewal keeps a still-usable token for the current request, and the
  title retries with ForceRefresh on a 401. Concurrent requests for one
  relying party share one network round trip through the refresh lock. Also
  the shutdown presence `DELETE`, and presence confirmation. After the title
  publishes presence, a background thread checks that Xbox Live reports the
  account online (2 s, 5 s and 9 s after the write). On the first session after
  a long offline gap the service acknowledges the write but does not aggregate
  the record, so the thread re-asserts the same record with an explicit
  `titleId`, then once more with a renewed XSTS token, before reporting
  `Xbox presence not confirmed`. Confirmations run at most once per 15 s and
  never block a title thread: the game's own presence reads are answered
  immediately. After the first published record a heartbeat re-asserts the
  title's latest record (with an explicit `titleId`) following the official
  2610 runtime contract: the presence write response's `X-Heartbeat-After`
  header value (seconds) schedules the next heartbeat, and a missing, zero,
  unparseable header or a failed request falls back to the official 300 s
  default (`0x493e0` ms in the official runtime). A failed write renews the
  Xbox Live token once through XSTS and retries; presence cleared on exit or
  an account switch pauses the heartbeat and the previous account's record is
  dropped so it is never republished for the new account. Like the official
  runtime, the runtime itself publishes the automatic active record
  (`{"expiration":360,"state":"active"}`) as soon as a session is installed,
  before the title publishes its own (which then replaces it and keeps rich
  presence); while suspended (`XGameRuntimeSetSuspended(1)`, a loader
  extension for Wine runners that have no Windows app-state notification) the
  active heartbeat pauses and the inactive default record keeps the account
  online with the same `X-Heartbeat-After` scheduling, resuming the active
  record afterwards. WinHTTP is loaded dynamically on first use instead of being
  listed in the DLL import table, so loading the runtime during BLoader's
  DllMain cannot preload WinHTTP ahead of the loader's own hooks or disturb
  the game's presence traffic.
- `src/watchdog.rs`: shuts the hidden title down when its main window closes
  (Wine/Proton can otherwise leave the render loop and Xbox presence session
  alive) and gives up after a prolonged startup without any window.
- `src/threading.rs`: IXThreading (XAsync, XTaskQueue including shared
  composite ports and monitor notifications, thread flags). Each queue owns an
  independent lifecycle context, so terminating a composite queue cancels only
  that queue's pending callbacks and leaves sibling queues on the shared ports
  running; queue teardown waits for the callbacks it accepted and delivers a
  canceled status (`canceled=1`) to pending delayed callbacks and registered
  waiters. Delayed callbacks share one dedicated timer thread ordered by
  deadline. Wait-handle registrations are re-armed after every signal,
  unregistering releases them without invoking the callback, and spawning
  failures return the registration's accounting before reporting `E_FAIL`.
  XAsync cleans up zero-sized and failed completions before dispatching the
  completion callback so the same `XAsyncBlock` can be reused immediately,
  then keeps the terminal status readable without an internal state entry.
- `src/runtime.rs`: `QueryApiImpl` (the only export the game's statically
  linked GDK libraries resolve), XGame, XSystem, XSystemAnalytics, XNetworking,
  XGameRuntimeFeature, initialization exports, and the
  `XGameRuntimeSetHostSession` loader handoff, which may be called again at
  any time with a renewed or replaced account session. Every runtime class that the
  1.26.70 binaries request (`Minecraft.Windows.exe`,
  `Microsoft.Xbox.Services.C.Thunks.dll`, `PlayFabMultiplayerGDK.dll`,
  `libHttpClient.dll` and BLoader) is accepted with each interface revision
  they query; unknown classes return `E_NOTIMPL` like the Microsoft runtime.
  Startup timing is logged once through `since_init_ms` markers (session
  handoff and first signed request).
- `src/xstore.rs`, `src/xpackage.rs`, `src/xgamesave.rs`,
  `src/xpersistent_local_storage.rs`, `src/xaccessibility.rs`,
  `src/xgame_ui.rs`, `src/xgame_event.rs`, `src/xgame_streaming.rs`,
  `src/xappcapture.rs`, `src/xgame_invite.rs`, `src/xgame_protocol.rs`,
  `src/xgame_activation.rs`, `src/xlauncher.rs`, `src/xdisplay.rs`,
  `src/xuser_device.rs`, `src/xerror.rs`: pure Rust implementations for the
  extended GDK runtime classes (store/catalog/license queries, package
  identity, installation state and mount handles, game saves, the persistent
  local storage folder, accessibility and speech properties, title UI
  dialogs/pickers/text entry, telemetry events, cloud-streaming queries, app
  capture and broadcast metadata, invites, protocol/activation events, URI
  launch and display-timeout deferrals, HDR capability queries, device
  endpoints and error reporting) so the game does not need vendor DLLs for
  these surfaces.
- `src/xgamesave.rs` is a complete 61-slot `IXGameSaveImpl3` object that also
  serves `IXGameSaveImpl`/`IXGameSaveImpl2`. `IXGameSaveImpl4` (GDK 2504+,
  `{AB4AE4FB-6508-4950-A032-45FD4BF8C43B}`) appends the 17 `PFXGameSave*`
  PlayFab game-save methods and gets its own 78-slot table: the same 61
  function pointers followed by the 17 `PFXGameSave*` methods in
  `PFXGameSave.h` order, so a title that indexes an appended slot never reads
  past the table. `PFXGameSaveInitializeConfig`/`FreeConfig` validate flags
  and entity-auth/file-location fields and own a per-user save folder under
  `%LOCALAPPDATA%\xgameruntime\GameSave\PlayFabGameSave\<title>\<xuid>`
  (or the configured location); `GetFolderWithUiAsync/Result`,
  `GetRemainingQuota`, `UploadWithUiAsync/Result` and
  `SetSaveDescriptionAsync/Result` run through XAsync with quota accounting,
  folder-size progress and save description state, while the UI callback and
  response setters keep the official bookkeeping and enum validation. An
  object handed out as Impl4 keeps answering `QueryInterface` with that
  longer view, as COM requires.
  Providers, containers, updates and blobs are backed by a transactional
  folder store under `%LOCALAPPDATA%\xgameruntime\<user>\<config>` with
  JSON metadata, hex-encoded names, quota accounting and the packed blob
  result layout the GDK headers define. The runtime behaves like the
  Microsoft implementation and has no knowledge of BLoader: when BLoader's
  custom cloud saves are enabled, its own `QueryApiImpl` hook serves
  `CLSID_XGameSaveImpl` and the runtime's store is never reached.
- Runtime initialization pre-warms the exit lifecycle hook, WinHTTP exports
  (after BLoader's hooks are installed) and the default XTaskQueue worker
  pools so early game async work does not pay first-use setup costs. WinHTTP
  loading is retryable if the first attempt fails.

## Build

Cross-compiling from Linux with `cargo-xwin` and a local LLVM/clang-cl toolchain:

```bash
export PATH="$HOME/.local/toolchains/bin:$HOME/.local/toolchains/llvm/usr/bin:$HOME/.cargo/bin:$PATH"
export LD_LIBRARY_PATH="/usr/lib64/llvm23/lib64:$LD_LIBRARY_PATH"
cargo xwin build --release --target x86_64-pc-windows-msvc
```

The artifact is `target/x86_64-pc-windows-msvc/release/xgameruntime.dll`. It is
not embedded in BMCBL: GitHub Actions builds and publishes it as a release
asset, and the launcher downloads the pinned release over HTTPS, verifies its
SHA-256 checksum and caches it before deploying it into the Wine runner and
prefix (`WINEDLLOVERRIDES=xgameruntime=n,b` on the UMU path). That keeps one
runtime artifact for Linux and macOS Wine setups and lets the runtime ship
independently of the launcher.

## Releases

Pushing a `v<version>` tag runs `.github/workflows/windows-native-release.yml`,
which tests and builds the Windows x64 DLL natively and publishes two release
assets:

- `xgameruntime-<version>-windows-x64.dll`
- `xgameruntime-<version>-windows-x64.dll.sha256` (`<hex>  <filename>`)

BMCBL pins the version/tag and downloads these assets (not the source
archive) into `~/.cache/bmcbl/xgameruntime/<tag>/`, validating the checksum and
PE header before use.

## Security model

- On the UMU/Proton path the launcher pre-fills a small one-time bootstrap frame
  (`BMCBLXU3`: abstract Unix socket name plus a random key) into an anonymous
  stderr pipe inherited as the runner's stderr (`--assign-fd=2=4` survives the
  Steam Runtime container; stdin is replaced with `/dev/null` by
  pressure-vessel; Proton log redirection is disabled for managed launches).
  BLoader reopens its own Wine process fd 2 read-only via `/proc/self/fd/2`,
  reads the bootstrap frame, connects to the launcher's kernel-local abstract
  Unix socket (same-user `SO_PEERCRED` check plus key proof), receives the
  framed session payload over that socket, keeps draining runner stderr into
  `logs/bloader/compat-stderr.log`, and forwards the payload in process memory
  to `XGameRuntimeSetHostSession`. No credential is placed in the registry,
  environment variables, command line, or a temporary file.
- The bootstrap frame is only a socket name and one-time key; the session frame
  is bound to a 120-second window, a size limit, a SHA-256 digest and the socket
  channel type. Credentials are wiped with `zeroize` after parsing and are only
  retained in process memory.
- BLoader receives the session on Linux, validates it, and forwards it in
  process memory to `XGameRuntimeSetHostSession`. If the runtime is an older
  implementation without that export, BLoader falls back to its built-in XUser
  bridge. Direct Wine launches can still use the anonymous stdin transport
  marker (`stdin-v2`) for smoke tests.
- Log lines never carry credentials, headers, URLs or response bodies: network
  failures are reported as Win32 error codes only. `XErrorReport` records the
  status and the length of the title-supplied message, never its text, because
  that free text may echo URLs or service responses.

## Verification

```bash
cargo test
```

`cargo test` covers the ABI layout of every vtable (slot counts and struct
sizes), the `QueryApiImpl` class/interface matrix, XGameSave store round
trips, transactions, quota and packed result layout, task queue wakeups and
shared-port termination isolation, waiter re-arm/unregister/termination,
delayed-callback ordering and cancellation, XAsync completion cleanup and
block reuse, token policies and the presence confirmation helpers.

### Interface coverage

The `QueryApiImpl` class/interface matrix was audited against the official
`xgameruntime.dll` 2610 (x64 and arm64) and five independent open-source GDK
implementations. All 24 `X*Impl` classes and all 60 named interface revisions
are accepted with the documented ids; note that for six classes the CLSID
differs from the base interface IID (`XDisplay`, `XGameUi`, `XGameStreaming`,
`XGameActivation`, `XGameProtocol`, `XPackage`).

Five GUIDs present in the official 2610 table are deliberately **not**
accepted, because no public source gives the vtable length their revisions
require and serving a short table would let calls run past its end:

| Family | GUID |
| --- | --- |
| XGameUi | `{72C4E70F-4A67-481B-BB84-AA72EDA14FE5}` |
| XGameUi | `{FC0B9BD0-8898-4643-BEE0-4EE6EE034CB6}` |
| XGameStreaming | `{AEBDFE78-4394-49FF-BA3A-001956457044}` |
| XGameStreaming | `{7AC0B612-6354-49E8-8E16-FCFCAF681895}` |
| XPackage | `{BE3F3E9F-C4B3-424D-9A95-D1AF060559A5}` |

They answer `E_NOINTERFACE`, which titles handle as an optional interface;
Minecraft 1.26.70 references none of them.

The workspace was smoke-tested under Wine 11: loading the DLL, querying all
runtime classes (including the 1.26.70 `XGameActivation`, `XLauncher`,
`XDisplay`, `XGameUi`, `XGameEvent`, `XGameStreaming`, `XAppCapture` and
`XPersistentLocalStorage` classes), executing XTaskQueue callbacks, adding the
hosted XUser, retrieving the ID/gamertag/privileges, signing a presence token
request, and reading the session from the anonymous pipe (including the
UMU/Proton BLoader-to-runtime handoff and real game startup).
