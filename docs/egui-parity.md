# The window: screens and what is still to test

**In short:** every screen of the window (`app-egui/`) calls a function in `ck-admin-core` that the
`ck-forge` command line also uses, so both rest on the same engine. The workflows are not always identical: for
example, saving a profile in the window also sends its typed Wi-Fi password to the Hub, which `hub push` does not. The screens are built. Some of them
have not yet been tried on a real Windows PC or with a real stick.

| Screen | Engine function | Command line | Tried on Windows |
| --- | --- | --- | --- |
| Hub sign-in | `sign_in_url`, `sign_in_with_code`, `sign_out`, `vault` | `hub sign-in`, `hub sign-out`, `hub status` | yes |
| Profile: fields, Wi-Fi, recording | `Profile`, `Profile::save` | `profile new`, `profile check` | not yet |
| Profile: wallpaper | `add_wallpaper`, `wallpaper_data_url` | `profile wallpaper` | partly |
| Profiles on the Hub | `list_profiles`, `load_hub_profile`, `save_hub_profile` | `hub profiles`, `hub pull`, `hub push` | not yet |
| Base image: make or import | `catalog`, `create_base_image`, `import_image` | `image catalog`, `image create`, `image import` | not yet |
| Base image: from the Hub | `list_hub_images`, `download_hub_image` | `hub images`, `hub download` | yes |
| Base image: what it supports | `requires_signed_settings`, `supports_enrolment` | `image support` | yes |
| Write sticks | `ck_writer::list_disks`, then the elevated `ck-forge stick write` with its JSON progress file | `stick list`, `stick write` | not yet: the permission prompt, progress and cancel need a real run |
| Retire sticks | `list_sticks`, `retire_stick_credential` | `hub sticks`, `hub retire` | yes |

The Wi-Fi password is typed when sticks are written. It is never saved in the profile.

## Still to test on real machines

1. On Windows, against the develop Hub: sign in, edit and save a profile (with Wi-Fi and recording),
   download a base image, write and check two sticks, retire one.
2. The elevated write: the permission prompt, progress and cancel. Then boot a written stick.
3. Installer and updates on Windows: install over an older Keeper Forge (profiles and sign-in are kept),
   then let an older build find, check and install a newer one.
4. macOS: open the disk image, run the app, write a real stick ([testing-the-writer.md](testing-the-writer.md)),
   and let an older build offer a newer one.
5. A base image made with `image create --patch ck-os-patch.tar.gz` (without the patch it is a plain desktop), booted with `ck-vmtest` (it must PASS) and enrolled against the
   develop Hub.
