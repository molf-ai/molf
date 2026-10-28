# What macOS reads before it runs anything (MC1, D156): `molf.app` around the
# two binaries. The identifier in assets/macos/Info.plist is the phone
# client's, one name for the product on both systems; without it
# `UNUserNotificationCenter` aborts the process and GPUI turns system
# notifications off, which is the whole reason the bundle exists. The
# microphone line is molf's own; without it the question went to the
# terminal molf was started from.
#
# The result is the install step: `molf` (window and tray) and `molf-server`
# must sit next to each other (`current_exe`), so both move into
# `Contents/MacOS` and `bin/` keeps symlinks — `molf` on the command line is
# the same build, and a launch from the Dock is the one that has a bundle
# identifier.
#
# The tray is a bundle of its own inside (`Contents/Helpers/molf-tray.app`,
# `molf.app.tray`, `LSUIElement`), the way Chromium's and orca's helpers
# are: to LaunchServices a process is the bundle its executable sits in, and
# a tray inside `molf.app` was the app — the Dock's Quit for the window
# landed on it, and a launch of the app could find it already running
# (D326). It holds a copy of the same `molf`, not a link: the kernel names a
# process by the resolved path, and a link would make it `molf.app` again.
# The same layout is read by `molf_platform::bundle`; move both together.
{ pkgs, version }:
let
  plist = file: pkgs.writeText "Info.plist"
    (builtins.replaceStrings [ "@version@" ] [ version ] (builtins.readFile file));
  infoPlist = plist ../assets/macos/Info.plist;
  trayPlist = plist ../assets/macos/Info-tray.plist;

  # macOS asks for the icon as one `.icns` with every size inside, from the
  # same 1024px source the desktops get. Unlike Linux and Android, macOS
  # draws nothing around an icon: the rounded square must sit in an 824px box
  # on the 1024px canvas, or the icon stands a fifth larger than every other
  # one in the Dock.
  icns = pkgs.runCommand "molf.icns" { nativeBuildInputs = [ pkgs.imagemagick pkgs.libicns ]; } ''
    for size in 16 32 48 128 256 512; do
      magick ${../assets/icon/molf.png} -resize 824x824 -background none \
        -gravity center -extent 1024x1024 -resize "''${size}x''${size}" "icon-''${size}.png"
    done
    png2icns "$out" icon-16.png icon-32.png icon-48.png icon-128.png icon-256.png icon-512.png
  '';
in
''
  app="$out/Applications/molf.app"
  mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
  install -Dm644 ${infoPlist} "$app/Contents/Info.plist"
  install -Dm644 ${icns} "$app/Contents/Resources/molf.icns"
  mv "$out/bin/molf" "$out/bin/molf-server" "$out/bin/molf-hold" "$app/Contents/MacOS/"
  ln -s "$app/Contents/MacOS/molf" "$out/bin/molf"
  ln -s "$app/Contents/MacOS/molf-server" "$out/bin/molf-server"
  ln -s "$app/Contents/MacOS/molf-hold" "$out/bin/molf-hold"
  tray="$app/Contents/Helpers/molf-tray.app"
  install -Dm644 ${trayPlist} "$tray/Contents/Info.plist"
  install -Dm644 ${icns} "$tray/Contents/Resources/molf.icns"
  install -Dm755 "$app/Contents/MacOS/molf" "$tray/Contents/MacOS/molf"
''
