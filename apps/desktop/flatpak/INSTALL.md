# Flatpak installation

Install the downloaded bundle with:

```sh
flatpak install --user --bundle ./Cursor-Way-VERSION-Linux-x86_64-Flatpak.flatpak
```

Replace `VERSION` with the downloaded bundle's version. To update, download the
newer bundle and run the same command again. Flatpak keeps application updates
separate from the in-app updater.

A working Flatpak installation and access to Flathub are required. The GNOME
runtime is fetched on first install.

Filesystem access is limited to `~/.config/Cursor`, `~/.cursor-way-v3`, and the
system CA anchor directories needed for Cursor integration. Cursor process
control and CA installation use host actions; arbitrary terminal commands are
disabled.
