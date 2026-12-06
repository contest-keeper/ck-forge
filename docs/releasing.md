# Updates and releasing

Installed copies look for a newer build when they start, and every five minutes while open, and offer
to install it. On Windows the window
downloads the installer, checks its signature and runs it. On macOS it downloads the disk image,
checks it and opens it, and you drag the app to Applications. Every merge to `develop` publishes a
preview build to the develop feed; releases publish their own feed.

To make an update mandatory, set `min-version.txt` to the oldest version that may still run (for
example the version being released). A copy older than that must update before it can be used.

Updates are signed with `tools/update-signer`. Each environment has its own key in its Azure Key Vault,
made by the pipeline on its first run and read from there afterwards, so no key is stored in GitHub.
The signature also carries the version and system it is for (its signed comment), because the feed file is
not signed: the window refuses an installer whose signature was made for another version, so an older
signed installer cannot be offered as a new one. `cargo run --release --locked --manifest-path tools/update-signer/Cargo.toml -- sign <file> <version> <platform>` writes it.
It reads the private key from the environment variable `CK_UPDATE_SIGNING_KEY` (the base64 text of the key file; the
workflows take it from the Key Vault) and the public key from `CK_UPDATE_PUBKEY`. The check of each signature against that public key runs only when
`CK_UPDATE_PUBKEY` is set, so a manual signer must set it: without it a signature made with the wrong key is written
and installed copies would refuse it.
Never put the key on a command line or in a file of the repository.
Only the `bundle` job reads the private key, in the step that signs; the jobs that compile (Windows, macOS, `signer`)
never log in to Azure and never hold it, because a build script of any dependency would be able to read it.
The one exception is the first run of an environment: `prepare` logs in and builds `update-signer` to make the missing
key, and that build runs with the new key in reach. It happens once per environment, from a locked source tree.
`tools/check-key-scope` (run by the PR workflow) fails when a key is written to `$GITHUB_ENV` or a job with an Azure
login runs cargo.
The key must never be replaced: installed copies would refuse every later update. A release therefore
needs the production Hub (and its Key Vault) to be deployed.

The installer replaces an older Keeper Forge on the same PC and keeps the profiles and the Hub
sign-in. It always installs under Program Files.

To build the installer yourself: `tools/build-installer.ps1`.
