use crate::{Error, ExecOptions, GitSource, Instance, RequestOptions, Result, RunCommandRequest};
use std::time::Duration;
use url::Url;

pub(crate) struct PreparedGitSource {
    url: String,
    username: String,
    password: String,
    depth: u32,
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
    let depth = source.depth.unwrap_or(1);
    if depth == 0 || depth > i32::MAX as u32 {
        return Err(invalid("Git depth must be a positive 32-bit integer"));
    }
    Ok(PreparedGitSource {
        url: url.to_string(),
        username: username.into(),
        password: password.into(),
        depth,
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
git -c credential.helper= -c http.followRedirects=false clone --depth="$2" -- "$1" /workspace/repo
unset CREATEOS_GIT_USERNAME CREATEOS_GIT_PASSWORD
"#;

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
    source: PreparedGitSource,
    options: &RequestOptions,
) -> Result<()> {
    let mut guard = CleanupGuard(Some(sandbox.clone()));
    let mut request = options.clone();
    request.disable_retry = true;
    request.timeout = Some(request.timeout.unwrap_or(Duration::from_secs(180)));
    let result = sandbox
        .run_command(
            RunCommandRequest {
                command: "sh".into(),
                arguments: vec![
                    "-c".into(),
                    CLONE_SCRIPT.into(),
                    "createos-git-source".into(),
                    source.url,
                    source.depth.to_string(),
                ],
                standard_input: Some(format!("{}\n{}\n", source.username, source.password)),
                ..Default::default()
            },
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
            source: Some(source()),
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
    async fn clone_is_single_request_with_command_scoped_credentials() {
        let (instance, state, _server) = setup("success").await;
        initialize(
            &instance,
            prepare(&source(), &Url::parse("https://api.example.test").unwrap()).unwrap(),
            &RequestOptions::default(),
        )
        .await
        .unwrap();
        let calls = state.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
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
        let prepared =
            prepare(&source(), &Url::parse("https://api.example.test").unwrap()).unwrap();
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
