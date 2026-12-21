# Changelog

All notable changes to the CreateOS Rust SDK are recorded here.

## Unreleased

- Include in the upcoming 0.2.0 release: add archive sources and optional Git branch/tag/commit revisions.
  Source requests use `SandboxSource`; wrap Git values from the unpublished
  Git-only draft with `.into()`.
  Archive URLs stay on stdin and extraction enforces path, type, and size limits.

### Added

- Default source-created handles to `/workspace/repo` for buffered commands,
  streams, and managed processes; add SDK-side per-command directory overrides.
- Add create-time Git sources with credential-safe cloning and cleanup on initialization
  failure. Prepare the `0.2.0` minor release.
- Optional sandbox expiry through `CreateSandboxRequest::timeout_minutes`, with
  `expires_at` response fields and an optional final-minute SIGTERM warning.
- Checkpoint create, list, restore, and delete operations through
  `Instance::checkpoints`.
- Reusable disk and full snapshot create, get, list, and delete operations,
  plus sandbox restoration through `CreateSandboxRequest::snapshot_id`.
- Sandbox labels on create and response models, AND-matched label filtering in
  `Client::sandboxes`, and label merging through `Instance::set_labels`.

### Fixed

- Redact plaintext sandbox access tokens from debug output to prevent
  accidental disclosure in logs.

### Added

- Sandbox access token creation, inspection, rotation, and disabling methods.
- A separate sandbox handle that authenticates runtime operations with a delegated token.

### Changed

- Set the next crate version to `0.2.0`; the default user agent follows the crate version.
