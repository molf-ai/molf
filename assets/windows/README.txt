molf for Windows

Unpack this folder anywhere you like, for example to
%LOCALAPPDATA%\Programs\molf, and add that folder to PATH to type
`molf` in a terminal. Start molf.exe for the window.

The programs are not signed. On the first start Windows SmartScreen
says it protected your PC: choose "More info", then "Run anyway".

What is in the folder:
  molf.exe          the window
  molf.com          `molf` typed in a terminal: --status, --stop, --pair
  molf-server.exe   the daemon that keeps your terminals running
  molf-shim.exe     tells molf when Claude Code or Codex is working
  conpty.dll, OpenConsole.exe   the pseudoconsole molf runs shells in
  molf.png          the icon of notifications
