# CreateOS Rust SDK

Launch an isolated cloud sandbox, run real commands, stream output, move files,
open a preview URL, and tear everything down from async Rust.

## Your first sandbox

Add the published [createos crate](https://crates.io/crates/createos) and Tokio
to your project:

```sh
cargo add createos
cargo add tokio --features macros,rt-multi-thread
```

```rust,no_run
use createos::{Client, CreateSandboxRequest, RunCommandRequest};

#[tokio::main]
async fn main() -> createos::Result<()> {
    let client = Client::builder()
        .api_key("your-api-key")
        .build()?;

    let sandbox = client
        .create_sandbox(CreateSandboxRequest {
            name: Some("hello-rust".into()),
            shape: "s-4vcpu-4gb".into(),
            rootfs: Some("devbox:1".into()),
            ..Default::default()
        })
        .await?;

    let response = sandbox
        .run_command(
            RunCommandRequest {
                command: "sh".into(),
                arguments: vec!["-c".into(), "printf 'Rust says hello from '; uname -m".into()],
                ..Default::default()
            },
            Default::default(),
        )
        .await;

    let cleanup = sandbox.destroy().await;
    let response = response?;
    print!("{}", response.result.standard_output);
    cleanup?;
    Ok(())
}
```

```text
Rust says hello from x86_64
```

The builder configures authentication explicitly. Do not commit a real API key
to source control; inject it through your application's secret manager.
Additional builder methods configure the endpoint, timeout, and retry policy:

```rust,no_run
use createos::{Client, RetryOptions};
use std::time::Duration;

# fn example(api_key: String) -> createos::Result<()> {
let client = Client::builder()
    .api_key(api_key)
    .base_url("http://localhost:8080")
    .timeout(Duration::from_secs(30))
    .retry(RetryOptions {
        max_retries: 3,
        base_delay: Duration::from_millis(250),
        max_delay: Duration::from_secs(10),
    })
    .build()?;
# Ok(()) }
```

`Client::from_env()` reads `CREATEOS_API_KEY` and the optional
`CREATEOS_SANDBOX_BASE_URL`. Explicit builder values take precedence. Never
commit an API key to source control.

Authenticated operations send the token only as `X-Api-Key`. Health,
readiness, shape, and root-filesystem catalog requests intentionally omit it.
Use HTTPS for every non-loopback endpoint. For custom proxy or TLS settings,
pass a `reqwest::ClientBuilder` to `Client::builder().http_client(...)`; the SDK
still disables redirects so credentials cannot be forwarded to another origin.

## Organize sandboxes with labels

```rust
use createos::{CreateSandboxRequest, ListSandboxesOptions};
use std::collections::HashMap;

let sandbox = client.create_sandbox(CreateSandboxRequest {
    shape: "s-1vcpu-1gb".into(),
    rootfs: Some("alpine:3.20".into()),
    labels: HashMap::from([
        ("team".into(), "backend".into()),
        ("environment".into(), "test".into()),
    ]),
    ..Default::default()
}).await?;

let matches = client.sandboxes(ListSandboxesOptions {
    labels: HashMap::from([("team".into(), "backend".into())]),
    ..Default::default()
}).await?;

sandbox.set_labels(HashMap::from([
    ("environment".into(), "production".into()),
])).await?;
```

List filters use AND semantics. `set_labels()` merges the supplied keys into
the existing label map.

## Limit sandbox lifetime

```rust
let sandbox = client.create_sandbox(CreateSandboxRequest {
    shape: "s-1vcpu-1gb".into(),
    rootfs: Some("devbox:1".into()),
    timeout_minutes: Some(10),
    sigterm_before_expiry: true,
    ..Default::default()
}).await?;

println!("expires at {:?}", sandbox.data().expires_at);
```

`timeout_minutes` accepts 2–1440 whole minutes and starts when the sandbox first
reaches `running`. Activity and pause/resume do not extend the deadline.
`sigterm_before_expiry` requests a best-effort warning to managed workloads
during the final minute and requires `timeout_minutes`.

## Capture and restore snapshots

```rust
let snapshot = sandbox.create_snapshot(CreateSnapshotRequest {
    kind: SnapshotType::DISK.into(),
    name: Some("configured-workspace".into()),
}).await?;
let snapshot = client.snapshots().get(&snapshot.id).await?; // poll until ready
let restored = client.create_sandbox(CreateSandboxRequest {
    snapshot_id: Some(snapshot.id),
    ..Default::default()
}).await?;
```

Disk snapshots capture the filesystem. Full snapshots also retain memory and
must be restored with their captured CPU, memory, and disk sizes. Snapshot
capture requires a running source sandbox with no attached external disks.
Each account may retain up to five snapshots across both types. See the runnable
[snapshot example](examples/snapshots/README.md).

## Checkpoint a directory

```rust
let checkpoint = sandbox.checkpoints().create(CreateCheckpointRequest {
    path: "/workspace/project".into(),
    name: Some("before-update".into()),
}).await?;

sandbox.checkpoints().restore(&checkpoint.id).await?;
sandbox.checkpoints().delete(&checkpoint.id).await?;
```

Checkpoints provide local file history inside one running sandbox.
They restore to the original path, do not capture memory, and disappear with
the sandbox. System directories, mount points, overlapping paths, and paths
containing special files or hard links are rejected. See the runnable
[checkpoint example](examples/checkpoints/README.md).

## Delegate access to one sandbox

The owner can create one delegated token for a sandbox. Creation and rotation
return its plaintext value once; inspection returns only a redacted hint.

```rust,no_run
# use createos::{Client, RunCommandRequest};
# async fn example(client: Client) -> createos::Result<()> {
let sandbox = client.sandbox("sb-1").await?;
let created = sandbox.create_access_token().await?;
let worker = sandbox.with_access_token(&created.token)?;
let result = worker.run_command(
    RunCommandRequest { command: "echo".into(), arguments: vec!["hello".into()], ..Default::default() },
    Default::default(),
).await?;
println!("{}", result.result.standard_output);

let metadata = sandbox.get_access_token().await?;
println!("{:?}", metadata.token_hint);
let replacement = sandbox.rotate_access_token().await?;
// Give replacement.token to the worker instead of the old token.
sandbox.disable_access_token().await?;
# Ok(()) }
```

Keep the owner handle for token management. The delegated handle can operate
its bound sandbox, including commands, files, processes, computer use, pause,
resume, and destroy; it cannot manage tokens or account resources. Creating
another enabled token returns HTTP 409; rotation requires an existing token.
Disabling is idempotent. Revocation is immediate in the home region and
propagates asynchronously to peer regions.

## Documentation

- [CreateOS Sandbox overview](https://nodeops.network/createos/docs/Sandbox/Overview)
  explains the sandbox model, lifecycle, networking, storage, and isolation.
- [CreateOS Sandbox documentation](https://nodeops.network/createos/docs)
  contains the REST API reference and product guides.
- [Rust API reference](https://docs.rs/createos/latest/createos/) is published
  on docs.rs; run `cargo doc --open` to generate it locally.
- [Changelog](CHANGELOG.md) records SDK changes and the next package version.
- [Runnable examples](#examples) cover command execution, files, streaming,
  ingress, snapshots, networking, templates, managed processes, and desktop use.
- [Contributing guide](CONTRIBUTING.md) documents development checks and commit
  conventions.
- [Security policy](SECURITY.md) explains private vulnerability reporting.

### SDKs

- [TypeScript](https://github.com/NodeOps-app/createos-sandbox-sdk)
- [Go](https://github.com/NodeOps-app/createos-go-sdk)
- [Python](https://github.com/NodeOps-app/createos-python-sdk)
- [C#](https://github.com/NodeOps-app/createos-csharp-sdk)
- [Java](https://github.com/NodeOps-app/createos-java-sdk)
- [Rust](https://github.com/NodeOps-app/createos-rust-sdk)

## Stream output as it happens

Long-running commands do not need to disappear behind a buffered HTTP call:

```rust,no_run
# use createos::{Client, ExecStreamEventType, RunCommandRequest};
# async fn example(client: Client) -> createos::Result<()> {
# let sandbox = client.sandbox("sandbox-id").await?;
let mut stream = sandbox
    .stream_command(
        RunCommandRequest {
            command: "sh".into(),
            arguments: vec!["-c".into(), "for n in 1 2 3; do echo step-$n; sleep 1; done".into()],
            ..Default::default()
        },
        Default::default(),
    )
    .await?;

while let Some(event) = stream.next().await? {
    match event.kind.as_str() {
        ExecStreamEventType::STDOUT => print!("{}", event.data),
        ExecStreamEventType::STDERR => eprint!("{}", event.data),
        ExecStreamEventType::EXIT => println!("exit code: {:?}", event.exit_code),
        _ => {}
    }
}
# Ok(()) }
```

Stopping early is safe: dropping the stream closes its HTTP response body and
cancels the underlying request.

## Move files without shell escaping

```rust,no_run
# use createos::{Client, RequestOptions};
# async fn example(client: Client) -> createos::Result<()> {
# let sandbox = client.sandbox("sandbox-id").await?;
sandbox
    .files()
    .upload(
        "/workspace/config.json",
        br#"{"mode":"production"}"#.to_vec(),
        &RequestOptions::default(),
    )
    .await?;

let contents = sandbox
    .files()
    .download("/workspace/config.json", &RequestOptions::default())
    .await?
    .bytes()
    .await?;
# Ok(()) }
```

Uploads accept any value convertible to `reqwest::Body` and are never retried.
Downloads return a `reqwest::Response`, allowing either buffered or streaming
consumption. A per-request timeout covers the complete transfer.

For large transfers, override the timeout for that operation without changing
the client's default:

```rust,no_run
# use createos::{Client, RequestOptions};
# use std::time::Duration;
# async fn example(client: Client) -> createos::Result<()> {
# let sandbox = client.sandbox("sandbox-id").await?;
let transfer = RequestOptions {
    timeout: Some(Duration::from_secs(30 * 60)),
    ..Default::default()
};

sandbox
    .files()
    .upload("/workspace/archive.tar", Vec::<u8>::new(), &transfer)
    .await?;
let download = sandbox
    .files()
    .download("/workspace/archive.tar", &transfer)
    .await?;
# Ok(()) }
```

The timeout remains active while the response body is consumed. Uploads are
not retried because an arbitrary request body may not be safe to replay after a
partial write.

## Keep a process alive after disconnecting

Managed processes are resources rather than fragile terminal sessions. Start
one, reconnect from its output sequence, send binary input or signals, resize
its PTY, and wait for either the leader or its complete process tree:

```rust,no_run
# use createos::{Client, ManagedProcessCreateRequest, ManagedProcessWaitOptions, ManagedProcessWaitScope};
# use std::time::Duration;
# async fn example(client: Client) -> createos::Result<()> {
# let sandbox = client.sandbox("sandbox-id").await?;
let process = sandbox.processes().create(ManagedProcessCreateRequest {
    command: "python3".into(),
    arguments: vec!["-m".into(), "http.server".into(), "8080".into()],
    ..Default::default()
}).await?;

let completed = sandbox.processes().wait(
    &process.process_id,
    ManagedProcessWaitOptions {
        scope: Some(ManagedProcessWaitScope::TREE.into()),
        wait_timeout: Some(Duration::from_secs(30)),
        ..Default::default()
    },
).await?;
# Ok(()) }
```

## Turn a service into a URL

Create with ingress enabled, wait for the server to listen, then ask the
sandbox for its public URL:

```rust,no_run
# use createos::{Client, CreateSandboxRequest, ManagedProcessCreateRequest};
# use std::time::Duration;
# async fn example(client: Client) -> createos::Result<()> {
let sandbox = client.create_sandbox(CreateSandboxRequest {
    shape: "s-1vcpu-1gb".into(),
    rootfs: Some("devbox:1".into()),
    ingress_enabled: true,
    ..Default::default()
}).await?;

sandbox.processes().create(ManagedProcessCreateRequest {
    command: "python3".into(),
    arguments: vec!["-m".into(), "http.server".into(), "8080".into(), "--bind".into(), "0.0.0.0".into()],
    ..Default::default()
}).await?;
sandbox.wait_for_port(None, 8080, Duration::from_secs(15)).await?;
println!("{}", sandbox.preview_url(8080)?);
# Ok(()) }
```

## Everything is already connected

Account-level services are available from the client:

```rust,no_run
# use createos::{Client, PaginationOptions};
# async fn example(client: Client) -> createos::Result<()> {
let templates = client.templates();
let networks = client.networks();
let disks = client.disks();

let custom_templates = templates.list(PaginationOptions::default()).await?;
let overlay_networks = networks.list(PaginationOptions::default()).await?;
let registered_disks = disks.list(PaginationOptions::default()).await?;
println!(
    "{} templates ready; networks={}; disks={}",
    custom_templates.len(),
    overlay_networks.len(),
    registered_disks.len()
);
# Ok(()) }
```

Sandbox-level services are available whenever a sandbox handle is created or
retrieved:

```rust,no_run
# use createos::Client;
# async fn example(client: Client) -> createos::Result<()> {
let sandbox = client.sandbox("sandbox-id").await?;
let files = sandbox.files();
let processes = sandbox.processes();
let mouse = sandbox.computer().mouse();
let keyboard = sandbox.computer().keyboard();
let windows = sandbox.computer().windows();
let screens = sandbox.computer().screens();
# Ok(()) }
```

## Connect sandboxes on a private network

Create an overlay network, attach a running sandbox, inspect the resulting
membership, then clean up in reverse order:

```rust,no_run
# use createos::{Client, NetworkCreateRequest};
# async fn example(client: Client) -> createos::Result<()> {
# let sandbox = client.sandbox("sandbox-id").await?;
let network = client.networks().create(NetworkCreateRequest {
    name: "agent-mesh".into(),
}).await?;
sandbox.attach_network(&network.id).await?;

let connected = client.networks().get(&network.id).await?;
for member in connected.members {
    println!("sandbox={} private-ip={} status={}",
        member.sandbox_id, member.ip_address, member.status);
}

sandbox.detach_network(&network.id).await?;
client.networks().delete(&network.id).await?;
# Ok(()) }
```

## Lifecycle reads like the domain

```rust,no_run
# use createos::{Client, ForkSandboxRequest, WaitOptions};
# async fn example(client: Client) -> createos::Result<()> {
# let sandbox = client.sandbox("sandbox-id").await?;
sandbox.pause().await?;
sandbox.wait_until_paused(WaitOptions::default()).await?;

let fork = sandbox.fork(ForkSandboxRequest::default()).await?;
sandbox.resume().await?;
fork.destroy().await?;
sandbox.destroy().await?;
# Ok(()) }
```

The `Instance` handle caches the latest server projection safely. Lifecycle
mutations and `refresh()` update it, while `id()`, `name()`, `status()`,
`ip_address()`, and `data()` provide synchronized reads.

## Build reusable templates

Build a sandbox root filesystem from a Dockerfile, follow its build logs, and
wait until the template is ready before creating a sandbox from its ID. See the
[custom template example](examples/custom_template/README.md) for the complete
workflow and cleanup.

## Automate a desktop

The desktop root filesystem supports screenshots, mouse and keyboard control,
clipboard access, and temporary noVNC connections. The
[desktop example](examples/desktop/README.md) exercises these operations.

## Errors stay inspectable

All operations return `createos::Result<T>`. Match `Error::Api(error)` to inspect
the HTTP status, stable API code, request ID, headers, endpoint, and raw body.
`Error::Command(error)` retains the complete response for a failed shell command,
and `Error::Timeout` identifies SDK polling timeouts.

```rust,no_run
# use createos::{Client, Error};
# async fn example(client: Client) {
match client.who_am_i().await {
    Ok(identity) => println!("user: {}", identity.user_id),
    Err(Error::Api(error)) => {
        eprintln!(
            "HTTP {}, code={:?}, request={:?}",
            error.status, error.code, error.request_id
        );
    }
    Err(Error::Timeout(duration)) => {
        eprintln!("operation timed out after {duration:?}");
    }
    Err(error) => eprintln!("request failed: {error}"),
}
# }
```

## Create from a Git repository

Pass a Git source to the create request. The SDK clones into `/workspace/repo`
before returning the handle, excludes source settings from the create API body,
and attempts sandbox destruction if cloning fails. Both API and clone URLs must
use HTTPS. The root filesystem must include Git and CA certificates (`devbox:1`
does). Credentials are supplied only through clone-command stdin; raw clone
errors are withheld.

```rust
let sandbox = client.create_sandbox(CreateSandboxRequest {
    shape: "s-1vcpu-1gb".into(), rootfs: Some("devbox:1".into()),
    source: Some(GitSource {
        url: "https://github.com/your-org/private-repo.git".into(),
        username: Some("x-access-token".into()),
        password: Some(std::env::var("GIT_ACCESS_TOKEN").unwrap_or_default()), depth: Some(1),
        ..Default::default()
    }.into()),
    ..Default::default()
}).await?;
// The repository is ready at /workspace/repo.
sandbox.destroy().await?;
```

Requires the upcoming `0.2.0` SDK release; until it is published, use the source
checkout. See the [runnable example](examples/private_git_repository/README.md) for setup, credential handling, and
cleanup. Omit credentials for public HTTPS repositories.

## Examples

Runnable examples live under [`examples/`](examples/):

- [Clone a private Git repository](examples/private_git_repository/README.md)
- [Hello world](examples/hello_world/README.md)
- [HTTP execution server](examples/execution_server/README.md)
- [Command streaming](examples/command_streaming/README.md)
- [Files and snapshots](examples/files_and_snapshots/README.md)
- [Reusable snapshots](examples/snapshots/README.md)
- [Checkpoints](examples/checkpoints/README.md)
- [Ingress preview](examples/ingress_preview/README.md)
- [Private overlay network](examples/network/README.md)
- [Custom template](examples/custom_template/README.md)
- [Managed process lifecycle](examples/managed_process/README.md)
- [Desktop and noVNC](examples/desktop/README.md)

Run one with the API key in the environment:

```sh
export CREATEOS_API_KEY="your-api-key"
cargo run --example hello_world
```

## Development

Tool versions are pinned in `.tool-versions` for asdf:

```sh
asdf install
make check
make test
```

Commits follow Conventional Commits and are validated locally and in pull
requests. See [CONTRIBUTING.md](CONTRIBUTING.md) for accepted types and examples.

The CI pipeline runs `rustfmt`, Clippy with warnings denied across all targets
and examples, the complete test suite, and rustdoc.

## Package layout

```text
src/client.rs     client configuration and account operations
src/instance.rs   stateful sandbox lifecycle and commands
src/services.rs   files, processes, templates, networks, disks, and desktop APIs
src/models.rs     public request, response, option, and wire-value contracts
src/transport.rs  HTTP, JSend, retries, timeouts, and authentication
examples/         independently runnable programs
```

## About CreateOS

[CreateOS](https://createos.sh) is an execution and governance platform for AI
agents and applications. Learn more about isolated Firecracker-based workloads
on the [CreateOS Sandbox product page](https://createos.sh/products/sandbox).

## License

This SDK is available under the [MIT License](LICENSE).

Sandboxes created from a Git source default commands, streams, and managed
processes to `/workspace/repo`. A per-command absolute working directory
overrides this default for that call. The default belongs to the SDK handle,
is preserved by delegated handles and forks, and is not restored when connecting
to an existing sandbox by ID. File-transfer paths keep their existing behavior.

## Archive sources and Git revisions (0.2.0)

`CreateSandboxRequest.source` accepts `Option<SandboxSource>`. If using the
earlier unpublished Git-only draft, change `Some(git_source)` to
`Some(git_source.into())`; `SandboxSource::Git` and
`SandboxSource::Archive` are also explicit constructors. Git settings add
`revision: Some("feature/my-branch".into())` for an advertised branch, tag, or
full 40/64-hex commit. Revision checkouts use detached HEAD; omitted revisions
retain the normal shallow clone. See `GIT_REVISION` in the private Git example.

```rust
let source = ArchiveSource {
    url: std::env::var("ARCHIVE_URL")?,
    strip_components: 1,
};
let sandbox = client.create_sandbox(CreateSandboxRequest {
    shape: "s-1vcpu-1gb".into(), rootfs: Some("devbox:1".into()),
    source: Some(source.into()), ..Default::default()
}).await?;
```

Archives support TAR, TAR.GZ/TGZ, and ZIP, require Python 3 and CA certificates
in the image, and extract into `/workspace/repo` before returning. `devbox:1`
includes these prerequisites. `strip_components` defaults to zero and accepts
0–32; wrapper directories are never stripped automatically. HTTPS signed query
URLs are supported and sent only on stdin. Native debug output redacts the URL.
Downloads are limited to 100 MiB, expanded content to 512 MiB and 10,000 entries.
Traversal, absolute paths, links, and special entries are rejected. Redirects
are limited to five HTTPS locations. Extraction stages privately then renames
into place; an existing checkout causes failure. Commands, streams, and managed
processes default to the checkout. Initialization errors trigger independent
best-effort destruction; source settings never enter the REST create body.

Run the [archive example](examples/archive_repository/README.md).
