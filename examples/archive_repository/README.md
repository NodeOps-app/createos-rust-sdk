# Create from an archive

Build the SDK checkout, set `CREATEOS_API_KEY` and `ARCHIVE_URL` (HTTPS TAR,
TAR.GZ/TGZ, or ZIP), then run `cargo run --example archive_repository`.
The example strips one wrapper component; use zero to preserve archive paths.
`devbox:1` provides Python 3 and CA certificates. The URL is sent only on stdin,
including signed queries. Destroy the returned handle after work finishes.
