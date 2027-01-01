# Install Argus Linux on Debian or Bazzite

The same per-user installer has been tested on **Debian 13.8 and Bazzite 45 with KDE Plasma**, on x86-64 hardware. It requires Python 3 and runs without `sudo`.

## Install

1. Open the [release page](https://github.com/NullWandererr/argus-linux/releases/latest). Under **Assets**, download the `.run` installer and its matching `.run.sha256` file into an empty directory.
2. Open a terminal in that directory and run:

   ```sh
   sha256sum --check ./Argus-Linux-*.run.sha256 && sh ./Argus-Linux-*.run
   ```

   The installer runs only if the checksum matches. If verification fails, download both files again from the same release.
3. Open the KDE application menu, search for **Argus** and press **Enter**.

## Portable AppImage

Download the x86-64 `.AppImage` and its matching `.AppImage.sha256` from the [latest release](https://github.com/NullWandererr/argus-linux/releases/latest). In an otherwise empty download directory:

```sh
sha256sum -c ./*.AppImage.sha256 && chmod +x ./*.AppImage && ./*.AppImage
```

The AppImage runs directly. It shares Argus preferences and history with the per-user installation. It requires glibc 2.39 or newer and desktop graphics libraries. If FUSE is unavailable, run `./Argus-Linux-*.AppImage --appimage-extract-and-run`. Argus then uses the same extraction mode for its KDE keyboard shortcut and when restarting after an in-app update.

Open the AppImage once to register its taskbar icon in your profile. In KDE, choose your shortcut under **Settings → Keyboard shortcuts → Open Argus**. If you move or rename the AppImage, open it from its new location to update the launcher.

To manage Argus with [AppManager](https://github.com/kem-a/AppManager), import the AppImage into AppManager. It reads the packaged version and checks GitHub Releases for updates. Close Argus before applying an update.

For updates without AppManager, close Argus and replace the old image at the same path, or use [AppImageUpdate](https://github.com/AppImageCommunity/AppImageUpdate). With its command-line tool, run `appimageupdatetool -O /path/to/Argus.AppImage` to update in place. The tool fetches the published `.zsync` index automatically.

## Choose your display language

The installer includes all [14 interface languages](../../.github/README.md#interface-languages), including English and Spanish. Open **Settings → Language and appearance → Display language** to choose yours.

## Update

Open **About → Check for updates**. When a newer revision is available, choose **Restart and update**. Argus downloads the package for your installation, verifies its SHA-256 against GitHub Releases and reopens. Your shortcut, preferences and history are preserved. You can postpone the update or turn off automatic checks in **About**.

If your copy has no **Check for updates** button, including the original r6 download, install the refreshed r6 package once. For an AppImage, close Argus and replace the old image at the same path. For a per-user installation, close Argus and run the verified `.run` again. Both copies display revision 6.

## Package provenance

The published x86-64 installer was built on Debian and verified on Debian and Bazzite.

Revision 6 of application version `0.1.0-alpha.1` provides the installer and AppImage with the same executable and Linux third-party notices. The AppImage also includes its runtime license.

To reproduce the AppImage from the matching installer, use Python 3, binutils, squashfs-tools, desktop-file-utils and zsync. Use the x86-64 binary and license from the [pinned Type 2 runtime](https://github.com/AppImage/type2-runtime/tree/fedfad51acc2860b2916a1eef32ba4a500ff31ef). The script checks the runtime digest before building.

```sh
python3 packaging/linux/build-appimage.py ./Argus-Linux-*.run ./runtime-x86_64 ./runtime-LICENSE ./dist --revision 6
```
