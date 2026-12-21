use super::*;
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn source_preflight_and_redaction() {
    let base = Url::parse("https://api.example.test").unwrap();
    for revision in [
        "", "@", "-main", "/main", "main/", "main.", "a..b", "a@{b", "a b", "a?b", "a\\b", "a//b",
        ".main", "a/.ref", "a.lock",
    ] {
        assert!(
            prepare(
                &GitSource {
                    revision: Some(revision.into()),
                    ..Default::default()
                },
                &base
            )
            .is_err()
        );
        assert!(!validate_revision(revision));
    }
    for revision in [
        "main",
        "feature/archive",
        "v1.0.0",
        "0123456789abcdef0123456789abcdef01234567",
        "refs/heads/main",
    ] {
        assert!(validate_revision(revision));
    }
    let source = ArchiveSource {
        url: "https://archive.example.test/repo.zip?signature=private-value".into(),
        strip_components: 1,
    };
    let request = crate::CreateSandboxRequest {
        source: Some(source.clone().into()),
        ..Default::default()
    };
    assert!(
        !serde_json::to_string(&request)
            .unwrap()
            .contains("private-value")
    );
    assert!(!format!("{request:?}").contains("private-value"));
    assert!(prepare_source(request.source.as_ref().unwrap(), &base).is_ok());
    for url in [
        "http://archive.example.test/repo.zip",
        "https://user:pass@archive.example.test/repo.zip",
        "https:///user:pass@archive.example.test/repo.zip",
        "https://archive.example.test/a#fragment",
        "https://archive.example.test/a\\b",
        "https://archive.example.test/a b",
    ] {
        assert!(
            prepare_archive(
                &ArchiveSource {
                    url: url.into(),
                    ..Default::default()
                },
                &base
            )
            .is_err()
        );
    }
    assert!(
        prepare_archive(
            &ArchiveSource {
                strip_components: 33,
                ..source
            },
            &base
        )
        .is_err()
    );
}

#[test]
fn embedded_archive_script_extracts_and_rejects_unsafe_entries_offline() {
    let definitions = ARCHIVE_SCRIPT.split("\ntry:\n    main()").next().unwrap();
    let harness = r"
import io
with tempfile.TemporaryDirectory() as temporary:
    root = Path(temporary)
    good = root / 'good.zip'
    with zipfile.ZipFile(good, 'w') as archive:
        archive.writestr('wrapper/hello.txt', 'hello')
    staging = root / 'stage'
    staging.mkdir()
    extract_archive(good, root, staging, 1)
    assert (staging / 'hello.txt').read_text() == 'hello'
    for name in ['../escape', '/absolute', 'wrapper/../../escape']:
        bad = root / 'bad.zip'
        with zipfile.ZipFile(bad, 'w') as archive:
            archive.writestr(name, 'bad')
        try:
            extract_archive(bad, root, staging, 1)
        except Exception:
            pass
        else:
            raise AssertionError('unsafe archive accepted')
    bad = root / 'link.tar'
    with tarfile.open(bad, 'w') as archive:
        entry = tarfile.TarInfo('wrapper/link')
        entry.type = tarfile.SYMTYPE
        entry.linkname = '../escape'
        archive.addfile(entry)
    try:
        extract_archive(bad, root, staging, 1)
    except Exception:
        pass
    else:
        raise AssertionError('link accepted')
    payload = good.read_bytes()
    class OfflineOpener:
        def open(self, request, timeout):
            assert request.full_url.endswith('?signature=private-value')
            return io.BytesIO(payload)
    urllib.request.build_opener = lambda *args: OfflineOpener()
    DESTINATION = root / 'checkout'
    sys.stdin = io.StringIO('https://archive.example.test/repo.zip?signature=private-value\n')
    sys.argv = ['source', '1']
    main()
    assert (DESTINATION / 'hello.txt').read_text() == 'hello'
    MAX_EXPANDED = 2
    limited = root / 'limited'
    limited.mkdir()
    try:
        extract_archive(good, root, limited, 1)
    except Exception:
        pass
    else:
        raise AssertionError('size limit ignored')
";
    let output = Command::new("python3")
        .args(["-c", &format!("{definitions}\n{harness}")])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn embedded_git_script_fetches_branch_tag_and_full_commit_detached() {
    let root = std::env::temp_dir().join(format!(
        "createos-git-revision-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    let remote = root.join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(&remote)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "--quiet"]);
    git(&["config", "user.email", "test@example.test"]);
    git(&["config", "user.name", "Source Test"]);
    std::fs::write(remote.join("hello"), "hello").unwrap();
    git(&["add", "hello"]);
    git(&[
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "-m",
        "fixture",
    ]);
    git(&["branch", "archive-feature"]);
    git(&["branch", "tag"]);
    git(&["branch", "+plus"]);
    git(&["tag", "source-v1"]);
    let commit = git(&["rev-parse", "HEAD"]);
    for (index, revision) in ["archive-feature", "source-v1", "tag", "+plus", &commit]
        .iter()
        .enumerate()
    {
        let checkout = root.join(format!("checkout-{index}"));
        let script = CLONE_SCRIPT.replace("/workspace", checkout.to_str().unwrap());
        let mut child = Command::new("sh")
            .args([
                "-c",
                &script,
                "source-test",
                &format!("file://{}", remote.display()),
                "1",
                revision,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"x-access-token\n\n")
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let repository = checkout.join("repo");
        assert_eq!(
            std::fs::read_to_string(repository.join("hello")).unwrap(),
            "hello"
        );
        let head = Command::new("git")
            .arg("-C")
            .arg(&repository)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(head.stdout).unwrap().trim(), commit);
        assert!(
            !Command::new("git")
                .arg("-C")
                .arg(&repository)
                .args(["symbolic-ref", "-q", "HEAD"])
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}
