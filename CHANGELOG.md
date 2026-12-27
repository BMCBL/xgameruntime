# Changelog

## 0.1.0 (2026-12-27)

- First official xgameruntime release: Rust implementation of the Windows x64
  `xgameruntime.dll` interfaces for Minecraft Bedrock under Wine/Proton on
  Linux (and macOS Wine setups through BMCBL), covering XUser lifecycle and
  token/signature services, XGame/XSystem/XNetworking, XGameSave (Impl1-Impl3
  folder store and Impl4 PFXGameSave contract), XTaskQueue/XAsync, store,
  package, persistent local storage, accessibility, app capture, game UI,
  events, invites, protocol/activation, display, launcher, device and error
  reporting surfaces.
- Official 2610-runtime presence semantics: automatic default presence
  publication on session install, `X-Heartbeat-After`-scheduled heartbeats
  with the official 300 s fallback, suspend/resume pause and inactive presence
  support, per-relying-party XSTS renewal and sign-out/exit presence cleanup.
