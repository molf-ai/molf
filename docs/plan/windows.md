# Windows: демон и окно

**Состояние:** решено владельцем 2026-10-16 (D265): molf на Windows целиком
— демон и окно нативно, всё, что есть на Linux и macOS; демон в WSL —
отдельный отложенный шаг ([windows-wsl.md](windows-wsl.md)). Не начат;
первый срез — стенд, до кода порта. Ниже без пометки «решено» — допущения
по ресёрчу 2026-10-16 (шесть направлений, источники — в конце).

## Зачем

Агенты на Windows всё чаще живут без WSL: Claude Code с Git Bash всё равно
держит PowerShell основным инструментом, Codex исполняет команды в
PowerShell со своей песочницей. Демону нужны те же pty, хуки и оболочки,
что у человека, — на Windows, а не в WSL. Владелец: «там тоже надо будет на винде сделать
всё, что у нас есть и на маке и линуксе — иконку в трее, автоматический
запуск демона и т. д.».

## Что уже есть — замерено 2026-10-16

- **Зависимости собираются.** `cargo xwin check --target
  x86_64-pc-windows-msvc` с Linux: весь GPUI (437 крейтов), `ring`, `cpal`
  (WASAPI), `notify`, `uds_windows` проходят; с нуля 48 с, повторно ~1,5 с.
  Падает только наш код.
- **Наш код** — нижняя граница своих ошибок по крейтам: `molf-platform` 52,
  `molf-server` 46 (+15 в бинаре), `molf-session` 26 (+12; там явный
  `compile_error!`), `molf-agents` 26, `molf-proto` 9, `molf-client` 7,
  `molf-tls` 4, `molf` 4, `live` 2, `xtask` 1; тесты — ещё не меньше 115.
  Без ошибок: `molf-layout`, `molf-core`, `molf-settings`, `molf-keymap`,
  `molf-mobile`, `molf-voice`. С заглушками debug-сборка линкуется:
  `molf.exe` 86 МБ, `molf-server.exe` 27 МБ.
- **libghostty-vt** Zig собирает под `x86_64-windows-msvc` (~35 с) и
  `-gnu` (48 с); статическая библиотека линкуется с Rust-exe под msvc и
  работает (проверено под Wine 11). Ловушка: Zig кладёт
  `ghostty-vt-static.lib` и рядом `ghostty-vt.lib` — импорт-библиотеку DLL,
  которую `static=ghostty-vt` найдёт молча.
- **GPUI** на Windows — DirectX 11; без видеокарты DXGI отдаёт «Microsoft
  Basic Render Driver», то есть WARP, и GPUI берёт его сам. Release
  компилирует шейдеры `fxc.exe`, и `cfg` в его `build.rs` — ОС хоста:
  **окно собирается только на Windows**. Debug читает `.hlsl` из cargo
  registry во время работы — такой exe не переносится на другую машину.
- **Доступность:** GPUI отдаёт дерево AccessKit через `accesskit_windows` в
  UIA; `xa11y-windows` его читает — его CI гоняет UIA и `SendInput` на
  `windows-latest`.
- **Уведомления:** GPUI на Windows показывает toast сам, без ярлыка в меню
  «Пуск» (AUMID в `HKCU`).

## Шаги

### 1. Стенд — `cargo xtask windows-image` и `windows-live`

Своя Windows в KVM на машине владельца, как эмулятор у `mobile-live`. Код
— `crates/xtask/src/windows/` рядом с `mobile/emulator.rs`, плюс
`autounattend.xml` и `bridge.ps1`, порядка 500 строк. Без `nix build`
(TS5, правило владельца); `qemu`, `OVMF`, `swtpm`, `virtio-win`,
`xorriso`, `cargo-xwin` — из нашего nixpkgs в `nix develop`.

- **Образ** (решено: evaluation Windows 11 Enterprise текущей ветки — сейчас
  26H2, — пересобирается скриптом; Microsoft хеш не публикует, он
  закрепляется при первой загрузке, и смена файла по той же ссылке — повод
  пересобрать образ, а не ошибка). Оригинальный ISO
  — CD, рядом маленький ISO с ответами (`xorriso`); «Press any key» — QMP
  `send-key`. Обход TPM и Secure Boot ключами LabConfig — без состояния TPM
  рядом с образом. Пользователь `molf`, автовход навсегда (`LogonCount`
  9999, потом удалить `AutoLogonCount`), без блокировки, сна и заставки,
  OpenSSH из MSI (компонент Windows требует Windows Update). Дальше по ssh
  с сетью: VS Build Tools (`VC.Tools.x86.x64` и Windows SDK — `fxc.exe`),
  `rustup` без тулчейна, Zig по версии Ghostty с хешем, исключения
  Defender, обновления выключены, `slmgr /ato`.
- **Прогон** `windows-live [фильтр]`. Одноразовый `run.qcow2` поверх
  образа и постоянный `cache.qcow2` (диск `M:` — `target/`, `RUSTUP_HOME`,
  `CARGO_HOME`). ssh только на `127.0.0.1`, по ключу. Дерево — `git
  ls-files` плюс `vendor/ghostty` через `tar` в ssh. Слои 1–2 — по ssh.
  Слой 3 — через мост. Улики — QMP `screendump` с хоста и логи обратно.
  Каждый прогон печатает остаток срока evaluation и просит пересобрать
  образ, когда осталось меньше трёх дней.
- **Мост в сессию стола.** Всё, что запущено из ssh, живёт в Session 0 и
  стола не видит. Задача планировщика с входом Interactive идёт в сессии
  вошедшего `molf` (как `run_helper.ps1` у Qt minicoin): `.cmd`-обёртка
  ставит окружение и пишет код выхода в файл, `windows-live` ждёт файл, а
  не состояние задачи. Отвергнуты: агент в автозагрузке (Chromium, GNOME)
  — свой протокол; служба с `CreateProcessAsUser` (Firefox) — нужен SYSTEM;
  `psexec -i` — теряет вывод.
- **Быстрый цикл на Linux:** `cargo xwin check --target
  x86_64-pc-windows-msvc` в обычной проверке (замерено выше); пока
  `ghostty-vt` не знает Windows — с `GHOSTTY_VT_LIB_DIR` на пустую
  библиотеку.

Не взяты: wfvm как зависимость — `nix build`, nixpkgs 2023-го, `-snapshot`
не даёт постоянного диска, и с 2024 по май 2026 он молчал; его
`autounattend` — образец. dockur/windows — docker, без ssh и оверлеев.
Packer (`rgl/windows-vagrant`) — инструмент вне Nix под BUSL; его список
ISO — образец. GitHub CI — решено владельцем: не нужно.

**Проверка:** в VM пример из репозитория самого GPUI открывает окно на WARP
(`is_software_emulated` в логе), `xa11y-windows` через мост видит его
дерево, скриншот QMP показывает окно. Так GPUI, UIA и мост проверены до
нашего кода — как велит правило «сначала пример платформы».

### 2. Собирается под Windows

`cfg` на Unix-куски, пути и права; `ghostty-vt` учит цель Zig для
Windows и линкует статическую библиотеку по полному имени.

- Пути — через `SHGetKnownFolderPath`, не переменными окружения (D207):
  настройки — `%APPDATA%\molf`; состояние, журнал, сокеты, замок, шимы —
  `%LOCALAPPDATA%\molf`. `windows.json` не в Roaming: он про мониторы этой
  машины. Проверки uid и 0700 — ACL профиля. Туда же — всё, что демон
  пишет для сессий: `claude-hooks.json`, `molf-hook.exe`, `bashrc` для Git
  Bash; не в `%TEMP%`, его чистят «Контроль памяти» и «Очистка диска»
  ([temp-cleanup.md](temp-cleanup.md) — так файлы уже пропадают на macOS).

**Проверка:** `cargo xwin check` чистый на Linux; в VM собирается весь
workspace, тесты крейтов без pty и демона (`molf-layout`, `molf-core`,
`molf-settings`, `molf-keymap`, `molf-proto`, `molf-platform`,
`molf-client`) зелёные.

### 3. Демон

- **Транспорт.** AF_UNIX через `uds_windows` (уже в `Cargo.lock`), путь в
  `%LOCALAPPDATA%\molf` — тот же код, готовность и `shutdown(SD_SEND)`, на
  котором держится порядок хуков. Ожидание `poll` + pipe (`wake.rs`)
  меняется на крейт `polling` на всех платформах: `Poller` с сокетом,
  будильник — `notify()`, бэкенды epoll, kqueue и IOCP/AFD. В `Transport`
  `raw_fd()` становится источником (`BorrowedFd` / `BorrowedSocket`).
  Неблокирующее чтение по готовности обходит и баг afunix.sys: блокирующий
  `recv` теряет закрытие пира. Замена на Unix — с повторным замером D110 и
  D112 (`research/perf`). Отвергнуты: named pipes — DACL, захват имени,
  доступ по SMB и экземпляры вручную, нет half-close; `WSAEventSelect`
  навсегда делает сокет неблокирующим (ломает D110); поток-читатель —
  `tungstenite` не делится на половины.
- **ConPTY.** Свои `conpty.dll` и `OpenConsole.exe` из NuGet
  `Microsoft.Windows.Console.ConPTY` (MIT, Windows 10 1809+), версия и
  хеш закреплены (решено владельцем 2026-10-16); системный — запасной путь
  для диагностики. Так делают
  WezTerm, VS Code (`windowsUseConptyDll`), herdr: системный conhost
  Windows 10 обновлять не будут, а с 1.22 ConPTY пропускает VT приложения
  насквозь — OSC 7/133/9;9/8, kitty keyboard, мышь, 2026. Флаги:
  `GLYPH_WIDTH_GRAPHEMES`, без `INHERIT_CURSOR`; биты флагов из
  `portable-pty` не копировать — 0x8 сменил значение. После старта
  `ConptyReleasePseudoConsole`; конец вывода — `ERROR_BROKEN_PIPE` (как
  EIO); выход — handle процесса в том же `Poller`, код —
  `GetExitCodeProcess`; закрыть сессию — `ClosePseudoConsole`
  (`CTRL_CLOSE_EVENT` — как SIGHUP). Без Job с `KILL_ON_JOB_CLOSE` у
  сессий: убил бы и `code .` из шелла — жёстче Unix (DM5).
- **Клавиши.** ConPTY 1.22 всегда просит win32-input-mode, а ghostty его не
  кодирует: Shift+Enter и одиночный Esc нужно отдавать в этом формате, как
  `encode_windows_conpty_fallback` у herdr — спайк.
- **Кто запущен и где.** Группы процессов нет: агент — верхний
  `claude.exe` / `codex.exe` в цепочке потомков оболочки (как herdr, а не
  «младший с консолью», как WezTerm — тот попадёт в git самого агента);
  `claude` из npm — `node.exe`, узнаётся по argv. argv и cwd — из PEB
  (`NtQueryInformationProcess`). `Set-Location` в PowerShell cwd процесса не
  меняет — папка вкладки берётся только из интеграции оболочки.
- **Жизнь демона.** Свой `CreateProcessW` с `DETACHED_PROCESS |
  CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB` и без наследования
  handle — это и замена `fds.rs` (std всегда наследует); job родителя
  запрещает breakaway — повтор без флага. Logoff демон не переживает —
  службы нет (как и на Linux без [server-service.md](server-service.md)).
  Единственность — `LockFileEx` на дальнем смещении: замки Windows
  обязательные, и запись D242 в том же файле должна остаться читаемой;
  `File::try_lock` из std лочит весь файл. Остановка — именованное событие
  `Local\molf-server-stop-<pid>`. Окружение сессии — из реестра, заново
  при запуске каждой сессии (D266, как Windows Terminal с 1.18): поставил
  `claude` через winget — новая вкладка его видит без перезапуска molf.
  Способ — `CreateEnvironmentBlock` или своё чтение по образцу
  `til::env::regenerate`, выбирает спайк. Помощникам —
  `CREATE_NO_WINDOW`, детям ConPTY — стандартные handle `INVALID`, иначе
  унаследуют журнал демона.
- **Агенты.** Шим — `molf-server.exe` под именем `claude.exe` /
  `codex.exe`, роль по `argv[0]`, как уже у `molf-hook` (D225): `exec` на
  Windows нет, шим запускает агента и ждёт. Обязательно: обработчик Ctrl+C,
  возвращающий TRUE (не `SetConsoleCtrlHandler(NULL)` — наследуется агенту);
  агент в job `KILL_ON_JOB_CLOSE | SILENT_BREAKAWAY_OK` через
  `CREATE_SUSPENDED`; код выхода целиком, 32 бита; настоящий CLI ищется
  самим по `PATH` и `PATHEXT` мимо себя, `.cmd` — по абсолютному пути
  (CVE-2024-24576). Защита от петли шимов (`MOLF_SHIM_PID`) держалась на
  том, что `exec` сохраняет pid — теперь проверка «этот pid — мой предок» по
  цепочке родителей и времени создания. Так делают uv, Scoop, rustup, mise.
  Отвергнуты: `.cmd` — «Terminate batch job?» и разбор `%*`; `.ps1` —
  только PowerShell и политика выполнения.
- **Хуки.** `molf-hook.exe` — жёсткая ссылка или копия (symlink без
  Developer Mode не создать). Claude Code — exec-форма хука (`command` +
  `args`, без оболочки, с 2.1.139). Codex на Windows зовёт хук строкой
  через `pwsh -NoProfile -Command` (или `%COMSPEC% /C`); путь с пробелом
  или кириллицей в профиле — частый случай, `plain_path` будет отказывать —
  спайк (`command_windows`, 8.3-имя).
- **Оболочки.** По умолчанию: `terminal.shell` → `pwsh.exe` →
  `powershell.exe` → `%COMSPEC%`; `SHELL` на Windows не читается (как VS
  Code и Zed). PowerShell 7 и 5.1 — `-NoExit -Command <текст скрипта>`, как
  VS Code: текст, а не `. файл` (в 5.1 политика Restricted), и не
  `-EncodedCommand` (его блокируют антивирусы). cmd — `PROMPT` с OSC 133 и
  9;9 в окружении pty (рецепт Windows Terminal; кода выхода не даёт). Git
  Bash — наш `bashrc`, cwd через `pwd -W`. Разбор OSC 9;9 принимает голый
  путь `C:\…`.
- **Сеть телефона:** интерфейсы — `GetAdaptersAddresses` вместо
  `nix::ifaddrs`; `molf-tls` — без `mode` и `AsRawFd`.

**Проверка:** тесты демона слоя 1 (`end_to_end`, `sessions`, `agents`,
`proxy`, `slow_client`, `throughput`, `screens`) зелёные в VM. ConPTY — как
у Windows Terminal: создание и закрытие, точные байты, что ConPTY
добавляет сам (пролог `CSI c`, `?1004h`, `?9001h`). На `CSI c` ConPTY ждёт
ответа до секунды; наш движок отвечает сам (`CSI ? 62;22 c` — замерено
2026-10-16 на Linux), так что задержки быть не должно — подтвердить
спайком.

### 4. Окно — всё, что есть на Linux и macOS

Терминал, раскладка, список сессий, агенты, восстановление, настройки,
голос, телефон, другие хосты — по спеке, а Windows-особое ниже.

- **Свой демон.** Окно поднимает его само (A1), демон — трей (D104).
- **`molf` в терминале и с ярлыка** (решено владельцем 2026-10-16). Exe на
  Windows при сборке — консольный или оконный: у консольного с ярлыка
  рядом с окном открывается консоль, у оконного из терминала нет вывода, и
  оболочка его не ждёт. Поэтому файлов два: оконный `molf.exe` — для
  ярлыков, трея и автозапуска — и консольный `molf.com`, который `PATHEXT`
  ставит раньше `.exe`, когда в терминале набирают `molf`. `molf.com`
  отдаёт `--status`, `--stop`, `--pair`, `--devices` `molf-server`, а окно
  (`molf`, `molf DIR`) запускает и выходит. Так сделаны `devenv.com` у
  Visual Studio и `inkscape.com` у Inkscape. Отвергнуты: один консольный
  exe — консоль рядом с окном; один оконный с `AttachConsole` — вывод
  после приглашения оболочки, кода выхода нет; отдельный `molf-cli.exe` —
  другое имя команды, чем на Linux и macOS.
- **Трей** `molf --tray`: свой `tray/windows.rs` на крейте `windows` (~200
  строк, сверяться с `tray-icon`): скрытое окно верхнего уровня, а не
  message-only — иначе после перезапуска Explorer не придёт
  `TaskbarCreated`; `SetForegroundWindow` до меню. Windows 11 прячет новые
  иконки в overflow, и точка внимания (TR5) по умолчанию не видна —
  внимание несут уведомления. Иконка по `SM_CXSMICON`, манифест
  PerMonitorV2. `NIF_GUID` привязан к пути exe — сборки из разных
  worktree спорят. Отвергнут `tray-icon` целиком — тянет `muda` и
  глобальные каналы.
- **Уведомления** — путь GPUI плюс `IconUri` в тот же ключ. Сейчас
  `set_app_identity` зовётся только в тестах — без него на Windows ни
  одного уведомления. Звук GPUI зашит в «тихо»: `agent.sound` на Windows не
  выполнить. Клик доходит, пока процесс жив; после — нужен COM-активатор,
  не сейчас.
- **Другие хосты.** `ControlMaster` в Win32-OpenSSH нет (#405, открыт с
  2016): каждая связь — новое рукопожатие. `SSH_ASKPASS` — `molf.exe`, плюс
  `SSH_ASKPASS_REQUIRE=force` (Windows 11) — ставить обе. Связь и заливка
  сервера — два `ssh`, пароль спросят дважды; заливка и `exec molf-server
  proxy` в одном `ssh` против кэша пароля Zed — сравнить в шаге.
- **Клавиши.** Windows на Linux-слое, `secondary` = ctrl (архив D6, K8) —
  предпосылка писалась, когда Windows не планировался, перепроверить.
  Исключение решено владельцем 2026-10-16: `ctrl-v` в терминале —
  вставка, как у Windows Terminal и Zed; программе клавиша возвращается
  строкой в `keymap.json`. `NAMED_KEYS` сверить с `gpui_windows`.
- **Слой 3.** В `crates/live` модуль `win.rs` поверх `xa11y-windows`: xa11y
  подключить и для Windows; процессы — Job Object (с оглядкой на breakaway
  демона); роли снять заново дампом (терминал в UIA — Document); один стол —
  `--test-threads=1`. Сценарии буфера обмена (PRIMARY нет), голоса и трея —
  свои.
- **Попутно, не обязательно для Windows:** дерево доступности в слое 2 —
  свой форк `gpui-pre` через `[patch]`, без PR в Zed (D268), когда первый
  тест слоя 2 этого потребует; до тех пор проверки по ролям и именам — в
  слое 3.

**Проверка:** слой 3 в VM — окно открывается, поднимает свой демон, эхо в
терминале видно через UIA и протокол, трей на месте, уведомление агента
приходит; приёмки terminal.md, windowing.md, sessions.md — как на Linux.

### 5. Поставка и живая проверка

Без `nix build`: архив или установщик с `molf.exe`, `molf.com`,
`molf-server.exe`, `molf-hook.exe`, `conpty.dll`, `OpenConsole.exe`. Формат (zip, MSI,
winget) и подпись (SmartScreen, Defender на неподписанный `claude.exe`,
который запускает `claude.exe`) — открыто. Живая проверка на настоящем
железе — решено: на машине, которую найдёт владелец; пункт появится в
«Ждут владельца», когда шаг 4 проверен на стенде.

## Не входит

Демон в WSL — [windows-wsl.md](windows-wsl.md). Windows как удалённый хост
по `ssh` (`molf-server proxy` за sshd с cmd или PowerShell) — потом.
Служба, переживающая logoff, — вместе с
[server-service.md](server-service.md).

## Спайки на стенде — `research/windows-<вопрос>/`

После шага 1, на Windows 10 22H2 и Windows 11:

- **транспорт:** эхо p50/p99 через `polling` против WSAPoll, пробуждения в
  покое, блокирующая запись 1 МБ, 3000 закрытий подряд (каждый EOF виден),
  хук ×1000 (порядок), connect от другого пользователя и сессии, сокет
  после `TerminateProcess`, кириллица в пути, точность `wait(3 мс)` при
  тике 15,6 мс;
- **ConPTY:** байты OSC 7/133/9;9/8/2, `CSI >1u`, 2004, 1006, 1049, 2026
  через системный и NuGet-ConPTY; пролог и задержка без ответа на DA1;
  Claude Code и Codex в pwsh — Shift+Enter, Esc, Ctrl+C, вставка, колесо;
  шторм ресайзов под TUI; что живёт после закрытия вкладки (`start /b`,
  `notepad`, игнорирующий `CTRL_CLOSE`);
- **демон:** запуск из окна, открытого из Explorer, Windows Terminal, VS
  Code и ssh — жив ли после закрытия окна; `LockFileEx` по дальнему
  смещению и чтение записи; `CreateEnvironmentBlock` против `regenerate`;
  cwd из PEB для pwsh, cmd, Git Bash;
- **шим и хуки:** шим в pwsh 7, 5.1, cmd, Git Bash — найден первым, Ctrl+C,
  `$LASTEXITCODE`, сироты; exec-хук Claude с пробелом и кириллицей в пути,
  мигает ли консоль, мс на событие; цена pwsh на хук Codex, доходят ли
  `MOLF_*`, доверие после обновления; обновление molf, пока шим занят;
  Defender и SmartScreen на шим;
- **окно:** GPUI на WARP с DirectComposition (запасной
  `GPUI_DISABLE_DIRECT_COMPOSITION`), RDP; toast — показ, замена, снятие,
  клик на Windows 10 и 11; трей после перезапуска Explorer; `molf` в
  pwsh, cmd и Git Bash — берётся ли `molf.com` (bash из MSYS может искать
  только `.exe`).

## Где смотреть

| что | где |
|---|---|
| libghostty-vt на Windows | herdr `build.rs` (цель Zig для msvc, `static=ghostty-vt-static`), `vendor/libghostty-vt.patches.md`; Windows у них в превью, архив — `herdr.exe` со своим ConPTY |
| ConPTY в Rust | `references/alacritty/alacritty_terminal/src/tty/windows/conpty.rs`, `references/herdr/vendor/portable-pty/src/win/psuedocon.rs` (свой dll, sha256, `HERDR_WINDOWS_CONPTY=system`) |
| Тесты ConPTY | microsoft/terminal `src/winconpty/ft_pty/ConPtyTests.cpp`, `src/host/ut_host/VtIoTests.cpp` |
| Процессы и cwd | herdr `src/platform/windows.rs` (`process_cwd`, цепочки npm и Git Bash), WezTerm `mux/src/localpane.rs` и `procinfo` |
| AF_UNIX на Windows | WezTerm `wezterm-mux-server-impl/src/local.rs`, Zed `references/zed/crates/net/src/` |
| Демон вне job | Zed `crates/remote_server/src/windows.rs` (`ShellExecute`), herdr (WMI) |
| Окружение из реестра | microsoft/terminal `src/inc/til/env.h` |
| Шим без `exec` | uv-trampoline `bounce.rs`, Scoop `rust/shim.rs`, mise `windows_shim_mode` |
| Интеграция PowerShell | VS Code `terminalEnvironment.ts`, `shellIntegration.ps1`; orca `windows-powershell-hook-launcher.ts` |
| Хуки Codex на Windows | openai/codex `codex-rs/hooks/src/engine/command_runner.rs` |
| Трей | tauri-apps/tray-icon `src/platform_impl/windows/mod.rs` |
| Уведомления | `gpui-pre-windows` `system_notifications.rs` |
| ssh на Windows | Zed `remote/src/transport/ssh.rs`; Win32-OpenSSH #405, #1726, #2115 |
| Мост в сессию стола | Qt minicoin `minicoin/util/run_helper.ps1` |
| Образ VM | M-Labs wfvm (`autounattend.nix`, `utils.nix`), rgl/windows-vagrant (`windows-evaluation-isos.json`) |
| UIA на CI | xa11y `scripts/run_integ_tests_windows.ps1`, `.github/workflows/ci.yml` |
| WARP в тестах | storytold/photocraft `crates/testkit/src/gpu.rs`, `.config/nextest.toml` (не больше четырёх WARP-устройств параллельно) |

## Из архива

Ничего, кроме зоны модификаторов (D6, K8: Windows — на Linux-слое,
`ctrl-shift-*`): в архиве Windows не планировался.
