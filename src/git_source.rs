use crate::{
    ArchiveSource, Error, ExecOptions, GitSource, Instance, RequestOptions, Result,
    RunCommandRequest, SandboxSource,
};
use std::time::Duration;
use url::Url;

pub(crate) struct PreparedGitSource {
    url: String,
    username: String,
    password: String,
    depth: u32,
    revision: String,
}

pub(crate) enum PreparedSource {
    Git(PreparedGitSource),
    Archive { url: String, strip: u32 },
}
impl From<PreparedGitSource> for PreparedSource {
    fn from(source: PreparedGitSource) -> Self {
        Self::Git(source)
    }
}
pub(crate) fn prepare_source(source: &SandboxSource, base: &Url) -> Result<PreparedSource> {
    match source {
        SandboxSource::Git(source) => prepare(source, base).map(PreparedSource::Git),
        SandboxSource::Archive(source) => prepare_archive(source, base),
    }
}
fn prepare_archive(source: &ArchiveSource, base: &Url) -> Result<PreparedSource> {
    if base.scheme() != "https"
        || source.strip_components > 32
        || source.url.contains('\\')
        || source.url.chars().any(|c| c <= ' ' || c == '\u{7f}')
    {
        return Err(invalid("Invalid archive source settings"));
    }
    let url = Url::parse(&source.url).map_err(|_| invalid("Invalid archive source URL"))?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || source
            .url
            .split('/')
            .nth(2)
            .is_some_and(|p| p.contains('@'))
        || source.url.contains('#')
    {
        return Err(invalid(
            "Archive source requires credential-free HTTPS without fragments",
        ));
    }
    Ok(PreparedSource::Archive {
        url: source.url.clone(),
        strip: source.strip_components,
    })
}
// Git ref names are intentionally case-sensitive.
#[allow(clippy::case_sensitive_file_extension_comparisons)]
fn validate_revision(revision: &str) -> bool {
    !revision.is_empty()
        && revision != "@"
        && !revision.starts_with(['-', '/'])
        && !revision.ends_with(['/', '.'])
        && !revision.contains("..")
        && !revision.contains("@{")
        && !revision
            .chars()
            .any(|c| c <= ' ' || c == '\u{7f}' || "~^:?*[\\".contains(c))
        && revision
            .split('/')
            .all(|p| !p.is_empty() && !p.starts_with('.') && !p.ends_with(".lock"))
}

fn invalid(message: &str) -> Error {
    Error::InvalidArgument(message.into())
}

pub(crate) fn prepare(source: &GitSource, base: &Url) -> Result<PreparedGitSource> {
    if base.scheme() != "https" {
        return Err(invalid("Git sources require an HTTPS CreateOS API URL"));
    }
    if (!source.kind.is_empty() && source.kind != "git")
        || source.url.contains('\\')
        || source
            .url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(invalid("invalid Git source type or URL"));
    }
    let mut url = Url::parse(&source.url).map_err(|_| invalid("invalid Git source URL"))?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || source
            .url
            .split('/')
            .nth(2)
            .is_some_and(|p| p.contains('@'))
        || source.url.contains(['?', '#'])
    {
        return Err(invalid(
            "Git sources require an HTTPS URL without credentials, query, or fragment",
        ));
    }
    if url.host_str() == Some("github.com") {
        let raw_path = source
            .url
            .split_once("://")
            .and_then(|(_, p)| p.split_once('/'))
            .map_or("", |(_, p)| p);
        let parts: Vec<_> = raw_path.split('/').collect();
        if parts.len() != 2
            || !git_name(parts[0])
            || parts[0].starts_with('.')
            || !git_name(parts[1].strip_suffix(".git").unwrap_or(parts[1]))
        {
            return Err(invalid("invalid GitHub repository URL"));
        }
        #[allow(clippy::case_sensitive_file_extension_comparisons)]
        if !url.path().ends_with(".git") {
            url.set_path(&format!("{}.git", url.path()));
        }
    }
    let username = source.username.as_deref().unwrap_or("x-access-token");
    let password = source.password.as_deref().unwrap_or_default();
    if username.is_empty()
        || username.contains(['\r', '\n', '\0'])
        || password.contains(['\r', '\n', '\0'])
        || (source.username.is_some() && password.is_empty())
    {
        return Err(invalid(
            "Git credentials must be single-line strings; username requires a password",
        ));
    }
    if source
        .revision
        .as_deref()
        .is_some_and(|r| !validate_revision(r))
    {
        return Err(invalid("Invalid Git revision"));
    }
    let depth = source.depth.unwrap_or(1);
    if depth == 0 || depth > i32::MAX as u32 {
        return Err(invalid("Git depth must be a positive 32-bit integer"));
    }
    Ok(PreparedGitSource {
        url: url.to_string(),
        username: username.into(),
        password: password.into(),
        depth,
        revision: source.revision.clone().unwrap_or_default(),
    })
}

fn git_name(value: &str) -> bool {
    !matches!(value, "" | "." | "..")
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

const CLONE_SCRIPT: &str = r#"set -eu
umask 077
command -v git >/dev/null
IFS= read -r CREATEOS_GIT_USERNAME
IFS= read -r CREATEOS_GIT_PASSWORD
export CREATEOS_GIT_USERNAME CREATEOS_GIT_PASSWORD
helper_dir=$(mktemp -d)
trap 'rm -rf "$helper_dir"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
cat > "$helper_dir/askpass" <<'ASKPASS'
#!/bin/sh
case "$1" in
  'Username for '*) printf '%s\n' "$CREATEOS_GIT_USERNAME" ;;
  'Password for '*) printf '%s\n' "$CREATEOS_GIT_PASSWORD" ;;
  *) exit 1 ;;
esac
ASKPASS
chmod 700 "$helper_dir/askpass"
unset GIT_CONFIG_COUNT GIT_CONFIG_PARAMETERS GIT_DIR GIT_WORK_TREE GIT_TEMPLATE_DIR
unset GIT_TRACE GIT_TRACE_PACKET GIT_TRACE_CURL GIT_CURL_VERBOSE
export GIT_ASKPASS="$helper_dir/askpass" GIT_TERMINAL_PROMPT=0 LC_ALL=C
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
mkdir -p /workspace
if [ -z "${3-}" ]; then
  git -c credential.helper= -c http.followRedirects=false clone --depth="$2" -- "$1" /workspace/repo
else
  mkdir /workspace/repo
  git -C /workspace/repo init --quiet
  git -C /workspace/repo remote add origin "$1"
  case "$3" in
    HEAD|refs/*)
      git -C /workspace/repo -c credential.helper= -c http.followRedirects=false fetch --depth="$2" --no-tags origin "$3"
      ;;
    *)
      is_commit=0
      case "$3" in
        *[!0-9a-fA-F]*) ;;
        *) case "${#3}" in 40|64) is_commit=1 ;; esac ;;
      esac
      if [ "$is_commit" = 1 ]; then
        git -C /workspace/repo -c credential.helper= -c http.followRedirects=false fetch --depth="$2" --no-tags origin "$3"
      else
        git -C /workspace/repo -c credential.helper= -c http.followRedirects=false fetch --depth="$2" --no-tags origin "refs/heads/$3" ||
          git -C /workspace/repo -c credential.helper= -c http.followRedirects=false fetch --depth="$2" --no-tags origin "refs/tags/$3"
      fi
      ;;
  esac
  git -C /workspace/repo checkout --quiet --detach FETCH_HEAD
fi
unset CREATEOS_GIT_USERNAME CREATEOS_GIT_PASSWORD
"#;

const ARCHIVE_SCRIPT: &str = r"import gzip
import os
import shutil
import stat
import struct
import sys
import tarfile
import tempfile
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path

MAX_DOWNLOAD = 100 * 1024 * 1024
MAX_EXPANDED = 512 * 1024 * 1024
MAX_ENTRIES = 10000
MAX_METADATA = 1024 * 1024
CHUNK = 64 * 1024
DESTINATION = Path('/workspace/repo')


def validate_url(value):
    parsed = urllib.parse.urlsplit(value)
    if (parsed.scheme != 'https' or not parsed.hostname or '@' in parsed.netloc
            or parsed.username is not None or parsed.password is not None
            or '\\' in value or '#' in value
            or any(ord(char) <= 32 or ord(char) == 127 for char in value)):
        raise ValueError('Invalid archive URL')
    return value


class HttpsRedirects(urllib.request.HTTPRedirectHandler):
    def __init__(self):
        self.count = 0

    def redirect_request(self, request, response, code, message, headers, new_url):
        self.count += 1
        if self.count > 5:
            raise ValueError('Archive redirect limit exceeded')
        validate_url(new_url)
        return super().redirect_request(request, response, code, message, headers, new_url)


class GuardedTar:
    def __init__(self, file):
        self.file = file

    def __getattr__(self, name):
        return getattr(self.file, name)

    def read(self, size=-1):
        if size < 0 or size > MAX_METADATA:
            raise ValueError('Archive metadata exceeds limit')
        return self.file.read(size)


class Extractor:
    def __init__(self, directory, strip):
        self.directory = directory
        self.strip = strip
        self.entries = 0
        self.nodes = set()
        self.directories = set()
        self.expanded = 0

    def path(self, name, directory):
        self.entries += 1
        if self.entries > MAX_ENTRIES or len(name) > 4096:
            raise ValueError('Archive entry limit exceeded')
        if '\x00' in name or '\\' in name or name.startswith('/'):
            raise ValueError('Invalid archive path')
        parts = name.split('/')
        if '..' in parts:
            raise ValueError('Invalid archive path')
        parts = [part for part in parts if part not in ('', '.')]
        if not parts and not directory:
            raise ValueError('Invalid archive file')
        if len(parts) <= self.strip:
            return None
        return Path(*parts[self.strip:])

    def reserve(self, path):
        if len(self.nodes) >= MAX_ENTRIES:
            raise ValueError('Archive filesystem entry limit exceeded')
        self.nodes.add(path)

    def mkdir(self, relative):
        current = Path()
        for part in relative.parts:
            current = current / part
            if current in self.nodes:
                if current not in self.directories:
                    raise ValueError('Archive file/directory collision')
            else:
                self.reserve(current)
                (self.directory / current).mkdir(mode=0o755)
                self.directories.add(current)

    def write(self, name, size, mode, stream):
        relative = self.path(name, False)
        if relative is None:
            return
        if size < 0 or size > MAX_EXPANDED - self.expanded:
            raise ValueError('Archive expanded size limit exceeded')
        self.mkdir(relative.parent)
        if relative in self.nodes:
            raise ValueError('Duplicate archive file')
        self.reserve(relative)
        target = self.directory / relative
        written = 0
        with target.open('xb') as output:
            while True:
                chunk = stream.read(CHUNK)
                if not chunk:
                    break
                written += len(chunk)
                self.expanded += len(chunk)
                if self.expanded > MAX_EXPANDED or written > size:
                    raise ValueError('Archive expanded size limit exceeded')
                output.write(chunk)
        if written != size:
            raise ValueError('Incomplete archive entry')
        target.chmod(0o755 if mode & 0o111 else 0o644)

    def directory_entry(self, name):
        relative = self.path(name, True)
        if relative is not None:
            self.mkdir(relative)


def check_zip_directory(path):
    size = path.stat().st_size
    with path.open('rb') as file:
        start = max(0, size - 65557)
        file.seek(start)
        tail = file.read(65557)
        index = tail.rfind(b'PK\x05\x06')
        if index < 0 or len(tail) - index < 22:
            raise ValueError('Invalid ZIP directory')
        fields = struct.unpack('<4s4H2IH', tail[index:index + 22])
        _, disk, central_disk, disk_entries, entries, central_size, offset, comment = fields
        if (disk or central_disk or disk_entries != entries or entries > MAX_ENTRIES
                or central_size > 16 * MAX_METADATA or offset + central_size != start + index
                or index + 22 + comment != len(tail)):
            raise ValueError('ZIP directory exceeds supported limits')
        file.seek(offset)
        central = file.read(central_size)
    position = 0
    count = 0
    while position < len(central):
        if central[position:position + 4] != b'PK\x01\x02' or len(central) - position < 46:
            raise ValueError('Invalid ZIP entry')
        name, extra, comment = struct.unpack_from('<3H', central, position + 28)
        position += 46 + name + extra + comment
        count += 1
        if count > MAX_ENTRIES or position > len(central):
            raise ValueError('ZIP entry limit exceeded')
    if count != entries:
        raise ValueError('Invalid ZIP entry count')


def extract_archive(download, scratch, staging, strip):
    extractor = Extractor(staging, strip)
    if zipfile.is_zipfile(download):
        check_zip_directory(download)
        with zipfile.ZipFile(download) as archive:
            for entry in archive.infolist():
                mode = entry.external_attr >> 16
                kind = stat.S_IFMT(mode)
                if kind not in (0, stat.S_IFREG, stat.S_IFDIR) or entry.flag_bits & 1:
                    raise ValueError('Unsupported ZIP entry')
                if entry.is_dir():
                    extractor.directory_entry(entry.orig_filename)
                else:
                    with archive.open(entry) as stream:
                        extractor.write(entry.orig_filename, entry.file_size, mode, stream)
        return
    raw = download
    with download.open('rb') as file:
        compressed = file.read(2) == b'\x1f\x8b'
    if compressed:
        raw = scratch / 'expanded.tar'
        total = 0
        with gzip.open(download, 'rb') as stream, raw.open('xb') as output:
            while True:
                chunk = stream.read(CHUNK)
                if not chunk:
                    break
                total += len(chunk)
                if total > MAX_EXPANDED:
                    raise ValueError('Expanded archive limit exceeded')
                output.write(chunk)
    with raw.open('rb') as file, tarfile.open(fileobj=GuardedTar(file), mode='r:') as archive:
        for entry in archive:
            if entry.isdir():
                extractor.directory_entry(entry.name)
            elif entry.type in (tarfile.REGTYPE, tarfile.AREGTYPE) and entry.sparse is None:
                with archive.extractfile(entry) as stream:
                    extractor.write(entry.name, entry.size, entry.mode, stream)
            else:
                raise ValueError('Unsupported TAR entry')


def main():
    url = validate_url(sys.stdin.readline().rstrip('\n'))
    strip = int(sys.argv[1])
    if not 0 <= strip <= 32 or DESTINATION.exists() or DESTINATION.is_symlink():
        raise ValueError('Invalid archive destination or strip count')
    DESTINATION.parent.mkdir(parents=True, exist_ok=True)
    staging = Path(tempfile.mkdtemp(prefix='.createos-source-', dir=DESTINATION.parent))
    try:
        with tempfile.TemporaryDirectory(prefix='createos-download-') as temporary:
            scratch = Path(temporary)
            download = scratch / 'download'
            opener = urllib.request.build_opener(HttpsRedirects())
            request = urllib.request.Request(url, headers={'User-Agent': 'CreateOS-Sandbox-Source'})
            total = 0
            with opener.open(request, timeout=30) as response, download.open('xb') as output:
                while True:
                    chunk = response.read(CHUNK)
                    if not chunk:
                        break
                    total += len(chunk)
                    if total > MAX_DOWNLOAD:
                        raise ValueError('Archive download limit exceeded')
                    output.write(chunk)
            extract_archive(download, scratch, staging, strip)
        os.replace(staging, DESTINATION)
    finally:
        if staging.exists():
            shutil.rmtree(staging)


try:
    main()
except Exception:
    print('Archive source initialization failed', file=sys.stderr)
    sys.exit(1)
";

// If an async caller drops initialization, schedule deletion of the allocated sandbox.
struct CleanupGuard(Option<Instance>);
impl Drop for CleanupGuard {
    fn drop(&mut self) {
        if let (Some(sandbox), Ok(runtime)) = (self.0.take(), tokio::runtime::Handle::try_current())
        {
            runtime.spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(30), sandbox.destroy()).await;
            });
        }
    }
}

pub(crate) async fn initialize(
    sandbox: &Instance,
    source: impl Into<PreparedSource>,
    options: &RequestOptions,
) -> Result<()> {
    let mut guard = CleanupGuard(Some(sandbox.clone()));
    let mut request = options.clone();
    request.disable_retry = true;
    request.timeout = Some(request.timeout.unwrap_or(Duration::from_secs(180)));
    let command = match source.into() {
        PreparedSource::Git(source) => RunCommandRequest {
            command: "sh".into(),
            arguments: vec![
                "-c".into(),
                CLONE_SCRIPT.into(),
                "createos-git-source".into(),
                source.url,
                source.depth.to_string(),
                source.revision,
            ],
            standard_input: Some(format!("{}\n{}\n", source.username, source.password)),
            ..Default::default()
        },
        PreparedSource::Archive { url, strip } => RunCommandRequest {
            command: "python3".into(),
            arguments: vec!["-c".into(), ARCHIVE_SCRIPT.into(), strip.to_string()],
            standard_input: Some(format!("{url}\n")),
            ..Default::default()
        },
    };
    let result = sandbox
        .run_command(
            command,
            ExecOptions {
                request,
                ..Default::default()
            },
        )
        .await;
    if result.is_ok_and(|r| r.result.exit_code == 0 && r.result.error_message.is_empty()) {
        guard.0 = None;
        return Ok(());
    }
    let cleanup_failed = !matches!(
        tokio::time::timeout(Duration::from_secs(30), sandbox.destroy()).await,
        Ok(Ok(()))
    );
    guard.0 = None;
    Err(Error::SourceInitialization {
        sandbox_id: sandbox.data().id,
        cleanup_failed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Client, CreateSandboxRequest, Sandbox};
    use axum::{
        Json, Router,
        body::to_bytes,
        extract::{Request, State},
        http::StatusCode,
        routing::{delete, post},
    };
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};

    const PASSWORD: &str = "offline-source-test-value";
    fn source() -> GitSource {
        GitSource {
            url: "https://github.com/team/.github-private".into(),
            password: Some(PASSWORD.into()),
            depth: Some(3),
            ..Default::default()
        }
    }

    #[test]
    fn source_is_sdk_only_and_debug_is_redacted() {
        let request = CreateSandboxRequest {
            source: Some(source().into()),
            ..Default::default()
        };
        let wire = serde_json::to_string(&request).unwrap();
        assert!(!wire.contains("source"));
        assert!(!wire.contains(PASSWORD));
        assert!(!format!("{request:?}").contains(PASSWORD));
        let decoded: CreateSandboxRequest =
            serde_json::from_value(json!({"source":{"password":PASSWORD}})).unwrap();
        assert!(decoded.source.is_none());
    }

    #[test]
    fn validation_rejects_bad_urls_depths_and_credentials() {
        let base = Url::parse("https://api.example.test").unwrap();
        assert_eq!(
            prepare(&source(), &base).unwrap().url,
            "https://github.com/team/.github-private.git"
        );
        for url in [
            "http://github.com/team/repo",
            "https://user:pass@github.com/team/repo",
            "https://github.com/team/..git",
            "https://github.com/team/.git",
            "https://github.com/team/repo?",
            "https://github.com/team/repo#",
            "https://github.com/team/repo\n",
        ] {
            assert!(
                prepare(
                    &GitSource {
                        url: url.into(),
                        ..source()
                    },
                    &base
                )
                .is_err()
            );
        }
        for depth in [0, 2_147_483_648] {
            assert!(
                prepare(
                    &GitSource {
                        depth: Some(depth),
                        ..source()
                    },
                    &base
                )
                .is_err()
            );
        }
        assert!(
            prepare(
                &GitSource {
                    username: Some("bad\nname".into()),
                    ..source()
                },
                &base
            )
            .is_err()
        );
        assert!(
            prepare(
                &GitSource {
                    username: Some("user".into()),
                    password: None,
                    ..source()
                },
                &base
            )
            .is_err()
        );
        assert!(
            prepare(
                &GitSource {
                    kind: "zip".into(),
                    ..source()
                },
                &base
            )
            .is_err()
        );
        assert!(prepare(&source(), &Url::parse("http://localhost:8080").unwrap()).is_err());
        let public = prepare(
            &GitSource {
                url: "https://git.example.test/group/repo.git".into(),
                ..Default::default()
            },
            &base,
        )
        .unwrap();
        assert_eq!(public.password, "");
        assert_eq!(public.depth, 1);
    }

    #[test]
    fn normalized_credentials_are_rejected_before_initialization() {
        let base = Url::parse("https://api.example.test").unwrap();
        for url in [
            r"https:\user:offline-value@git.example.test/repo.git",
            "https:///user:offline-value@git.example.test/repo.git",
            "https:////user:offline-value@git.example.test/repo.git",
        ] {
            let error = prepare(
                &GitSource {
                    url: url.into(),
                    ..Default::default()
                },
                &base,
            )
            .err()
            .expect("credentialed URL accepted");
            assert!(!error.to_string().contains("offline-value"));
        }
        let public = prepare(
            &GitSource {
                url: "HTTPS://git.example.test/team/repo.git".into(),
                ..Default::default()
            },
            &base,
        )
        .unwrap();
        let parsed = Url::parse(&public.url).unwrap();
        assert!(parsed.username().is_empty());
        assert!(parsed.password().is_none());
    }

    #[test]
    fn askpass_matches_prompt_prefix_instead_of_embedded_login() {
        let helper = CLONE_SCRIPT
            .split("<<'ASKPASS'\n")
            .nth(1)
            .unwrap()
            .split("\nASKPASS")
            .next()
            .unwrap();
        for (prompt, expected) in [
            (
                "Username for 'https://Username.example.test':",
                "UsernameBot\n",
            ),
            (
                "Password for 'https://UsernameBot@Username.example.test':",
                "offline-value\n",
            ),
        ] {
            let output = std::process::Command::new("sh")
                .args(["-c", helper, "askpass-test", prompt])
                .env("CREATEOS_GIT_USERNAME", "UsernameBot")
                .env("CREATEOS_GIT_PASSWORD", "offline-value")
                .output()
                .unwrap();
            assert!(output.status.success());
            assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
        }
        let unexpected = std::process::Command::new("sh")
            .args(["-c", helper, "askpass-test", "Unexpected Username prompt"])
            .output()
            .unwrap();
        assert!(!unexpected.status.success());
        assert!(unexpected.stdout.is_empty());
    }

    #[derive(Clone)]
    struct MockState {
        calls: Arc<Mutex<Vec<(String, Value)>>>,
        failure: &'static str,
    }
    struct Server(tokio::task::JoinHandle<()>);
    impl Drop for Server {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    async fn clone_command(
        State(state): State<MockState>,
        request: Request,
    ) -> (StatusCode, Json<Value>) {
        let body: Value =
            serde_json::from_slice(&to_bytes(request.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        state.calls.lock().unwrap().push(("POST".into(), body));
        if state.failure == "cancel" {
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
        let result = match state.failure {
            "success" => json!({"stdout":"","stderr":"","exit_code":0}),
            "agent" => json!({"stdout":"","stderr":"","error":PASSWORD}),
            _ => json!({"stdout":"","stderr":PASSWORD,"exit_code":1}),
        };
        (
            StatusCode::OK,
            Json(json!({"status":"success","data":{"result":result,"exec_ms":1}})),
        )
    }
    async fn destroy(State(state): State<MockState>) -> (StatusCode, Json<Value>) {
        state
            .calls
            .lock()
            .unwrap()
            .push(("DELETE".into(), Value::Null));
        if state.failure == "cleanup" {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"status":"error","message":PASSWORD})),
            );
        }
        (
            StatusCode::OK,
            Json(json!({"status":"success","data":{"status":"destroyed"}})),
        )
    }
    async fn setup(failure: &'static str) -> (Instance, MockState, Server) {
        let state = MockState {
            calls: Arc::default(),
            failure,
        };
        let router = Router::new()
            .route("/v1/sandboxes/{id}/exec", post(clone_command))
            .route("/v1/sandboxes/{id}", delete(destroy))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = Server(tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        }));
        let client = Client::builder()
            .api_key("offline")
            .base_url(format!("http://{address}"))
            .without_retry()
            .build()
            .unwrap();
        let instance = Instance::new(
            client.transport.clone(),
            Sandbox {
                id: "sb-source".into(),
                ..Default::default()
            },
        );
        (instance, state, server)
    }

    #[tokio::test]
    async fn archive_stdin_is_private_and_failures_clean_up() {
        let url = "https://archive.example.test/repo.zip?signature=private-value";
        for failure in ["success", "exit", "agent", "cleanup"] {
            let (instance, state, _server) = setup(failure).await;
            let prepared = prepare_archive(
                &ArchiveSource {
                    url: url.into(),
                    strip_components: 1,
                },
                &Url::parse("https://api.example.test").unwrap(),
            )
            .unwrap();
            let result = initialize(&instance, prepared, &RequestOptions::default()).await;
            let calls = state.calls.lock().unwrap();
            assert_eq!(calls[0].1["cmd"], "python3");
            assert_eq!(calls[0].1["stdin"], format!("{url}\n"));
            assert!(!calls[0].1["args"].to_string().contains("private-value"));
            assert_eq!(calls[0].1["args"][2], "1");
            if failure == "success" {
                assert!(result.is_ok());
                assert_eq!(calls.len(), 1);
            } else {
                let error = result.unwrap_err();
                assert!(matches!(error, Error::SourceInitialization { .. }));
                assert!(!format!("{error:?}").contains("private-value"));
                assert_eq!(calls.len(), 2);
            }
        }
    }

    #[tokio::test]
    async fn clone_is_single_request_with_command_scoped_credentials() {
        let (instance, state, _server) = setup("success").await;
        initialize(
            &instance,
            prepare(
                &GitSource {
                    revision: Some("feature/source".into()),
                    ..source()
                },
                &Url::parse("https://api.example.test").unwrap(),
            )
            .unwrap(),
            &RequestOptions::default(),
        )
        .await
        .unwrap();
        let calls = state.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].1["args"][5], "feature/source");
        assert_eq!(calls[0].1["stdin"], format!("x-access-token\n{PASSWORD}\n"));
        assert!(!calls[0].1["args"].to_string().contains(PASSWORD));
        assert_eq!(
            calls[0].1["args"][3],
            "https://github.com/team/.github-private.git"
        );
    }

    #[tokio::test]
    async fn failures_request_cleanup_without_leaking_output() {
        for failure in ["exit", "agent", "cleanup"] {
            let (instance, state, _server) = setup(failure).await;
            let error = initialize(
                &instance,
                prepare(&source(), &Url::parse("https://api.example.test").unwrap()).unwrap(),
                &RequestOptions::default(),
            )
            .await
            .unwrap_err();
            assert!(!error.to_string().contains(PASSWORD));
            assert!(!format!("{error:?}").contains(PASSWORD));
            assert!(
                matches!(error,Error::SourceInitialization{cleanup_failed,..} if cleanup_failed==(failure=="cleanup"))
            );
            assert_eq!(state.calls.lock().unwrap().len(), 2);
        }
    }

    #[tokio::test]
    async fn dropped_initialization_schedules_destruction() {
        let (instance, state, _server) = setup("cancel").await;
        let prepared = prepare_archive(
            &ArchiveSource {
                url: "https://archive.example.test/repo.zip?signature=private-value".into(),
                ..Default::default()
            },
            &Url::parse("https://api.example.test").unwrap(),
        )
        .unwrap();
        let task = tokio::spawn(async move {
            initialize(&instance, prepared, &RequestOptions::default()).await
        });
        tokio::time::timeout(Duration::from_secs(3), async {
            while state.calls.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        task.abort();
        let _ = task.await;
        tokio::time::timeout(Duration::from_secs(3), async {
            while !state
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|(method, _)| method == "DELETE")
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }
}

#[cfg(test)]
#[path = "source_tests.rs"]
mod source_tests;
