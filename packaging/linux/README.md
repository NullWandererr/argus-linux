# Install Argus Linux on Debian or Bazzite

The same per-user installer has been tested on **Debian 13.8 and Bazzite 45 with KDE Plasma**, on x86-64 hardware. It requires Python 3 and runs without `sudo`.

## Install

1. Open the [preview release](https://github.com/NullWandererr/argus-linux/releases/tag/linux-0.1.0-alpha.1-r2). Under **Assets**, download the `.run` installer and its matching `.run.sha256` file into an empty directory.
2. Open a terminal in that directory and run:

   ```sh
   sha256sum --check ./Argus-Linux-*.run.sha256 && sh ./Argus-Linux-*.run
   ```

   The installer runs only if the checksum matches. If verification fails, download both files again from the same release.
3. Open the KDE application menu, search for **Argus** and press **Enter**.

## Choose your display language

The installer includes all [14 interface languages](../../.github/README.md#interface-languages), including English and Spanish. Open **Settings → Language and appearance → Display language** to choose yours.

## Update

Close Argus and repeat the installation steps with the two files from the new release. Your preferences and history are available when you reopen the application.

## Package provenance

This preview installer was built and verified on Debian. The [manual Linux packaging workflow](../../.github/workflows/package-linux.yml) describes an Ubuntu build. Its output would have a different checksum and would need to be tested separately.

Installer revision 2 adds third-party notices for Linux dependencies. It contains the same Argus executable as the first installer for application version `0.1.0-alpha.1`. Reinstalling updates the notices in your per-user installation.
