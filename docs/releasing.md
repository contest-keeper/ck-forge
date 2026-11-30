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
The key must never be replaced: installed copies would refuse every later update. A release therefore
needs the production Hub (and its Key Vault) to be deployed.

The installer replaces an older Keeper Forge on the same PC and keeps the profiles and the Hub
sign-in. It always installs under Program Files.

To build the installer yourself: `tools/build-installer.ps1`.
