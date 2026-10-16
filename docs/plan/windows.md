# Windows: демон и окно

**Состояние:** решено владельцем 2026-10-16 (D265, D269): molf на Windows
целиком — демон и окно нативно, всё, что есть на Linux и macOS; минимум —
Windows 11, x86_64; без подписи exe; демон в WSL — отдельный отложенный шаг
([windows-wsl.md](windows-wsl.md)). Идёт в ветке `windows`: срез 1 (стенд)
сделан и переехал в спеку — TS11 [testing.md](../spec/testing.md), D272. Ниже без пометки «решено» — допущения по ресёрчу 2026-10-16 (шесть
направлений и сборка-эксперимент) и его ревью тем же днём.

## Зачем

Агенты на Windows всё чаще живут без WSL: Claude Code с Git Bash всё равно
держит PowerShell основным инструментом, Codex исполняет команды в
PowerShell со своей песочницей. Демону нужны те же pty, хуки и оболочки,
что у человека, — на Windows, а не в WSL. Владелец: «там тоже надо будет на
винде сделать всё, что у нас есть и на маке и линуксе — иконку в трее,
автоматический запуск демона и т. д.».

Цена, по оценке ревью (не замер): стенд — 1–2 недели, демон — 1–2 месяца,
окно со слоем 3 — 3–6 недель, поставка — 1–2 недели; всего 3–4 месяца. У
herdr одни Windows-файлы — около 7 тысяч строк. Дорого не число ошибок
компиляции, а поведение: ConPTY, процессы без `exec`, групп и переднего
плана, шимы в четырёх оболочках, Defender.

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
  `molf-mobile`, `molf-voice`.
- **libghostty-vt** Zig собирает под `x86_64-windows-msvc` (~35 с) и
  `-gnu` (48 с); статическая библиотека линкуется с Rust-exe под msvc и
  работает (проверено под Wine 11). Ловушка: Zig кладёт
  `ghostty-vt-static.lib` и рядом `ghostty-vt.lib` — импорт-библиотеку DLL,
  которую `static=ghostty-vt` найдёт молча. На `CSI c` движок отвечает сам
  (`CSI ? 62;22 c`, замер на Linux).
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

## Срезы

Каждый срез собирается, запускается на стенде и проверен названным слоем;
следующий не начинается, пока предыдущий не проверен, и сделанный уходит в
спеку. Ничего не собирается «с заглушками»: `molf-session` прямо запрещает
сборку, которая компилируется и ведёт себя не так (`pty.rs:126`), и это
правило остаётся — каждый срез включает Windows-ветку ровно того, что
проверяет.

**Если мешает GPUI — патч, а не обход** (решено владельцем, D271). Когда
Windows-бэкенд GPUI не даёт сделать срез — звук уведомлений зашит в
«тихо», `set_app_identity` не зовётся, или найдётся ошибка, — правка
ложится патчем на `gpui-pre-windows` (или другой его крейт) в
`vendor/patches/<крейт>/` с пином в `crates.toml`, как сейчас
`gpui-pre-macos`. На
стенде нет `nix develop` и его `shellHook`: `vendor/patch-crates.sh`
запускается там до `cargo` — из Git Bash (в Git for Windows есть `bash`,
`curl`, `tar` и `patch`) или самим `windows-live`, это решается в срезе 1.
Если патч исправляет ошибку, а не добавляет наше, — ссылка на PR или issue
в Zed в шапке патча, чтобы было видно, когда его убирать.

### 1. Стенд — `cargo xtask windows-image` и `windows-live`

Своя Windows 11 в KVM на машине владельца, как эмулятор у `mobile-live`.
Код — `crates/xtask/src/windows/` рядом с `mobile/emulator.rs`, плюс
`autounattend.xml` и `bridge.ps1`, порядка 500 строк. Без `nix build`
(правило владельца); `qemu`, `OVMF`, `swtpm`, `virtio-win`, `xorriso`,
`cargo-xwin` — из нашего nixpkgs в `nix develop`. Расходится с TS5, как
уже `mobile-live`: VM — окружение, которое тест сам не поднимет; при
переезде в спеку TS5 получает это исключение.

- **Образ** (решено: evaluation Windows 11 Enterprise текущей ветки — сейчас
  26H2, — пересобирается скриптом; Microsoft хеш не публикует, он
  закрепляется при первой загрузке, и смена файла по той же ссылке — повод
  пересобрать образ, а не ошибка). Оригинальный ISO — CD, рядом маленький
  ISO с ответами (`xorriso`); «Press any key» — QMP `send-key`. Обход TPM и
  Secure Boot ключами LabConfig — без состояния TPM рядом с образом.
  Пользователь `molf`, автовход навсегда (`LogonCount` 9999, потом удалить
  `AutoLogonCount`), без блокировки, сна и заставки, OpenSSH из MSI
  (компонент Windows требует Windows Update). Дальше по ssh с сетью: VS
  Build Tools (`VC.Tools.x86.x64` и Windows SDK — `fxc.exe`), `rustup` без
  тулчейна, Zig по версии Ghostty с хешем, обновления выключены, `slmgr
  /ato`. Исключения Defender — только `target/` и каталоги cargo: шим
  `claude.exe`, запускающий `claude.exe`, должен проверяться Defender'ом,
  как у людей.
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
- **С Linux:** `cargo xwin check --target x86_64-pc-windows-msvc` — явной
  командой, не в обычном цикле (принимает лицензию MSVC).

Не взяты: wfvm как зависимость — `nix build`, nixpkgs 2023-го, `-snapshot`
не даёт постоянного диска, и с 2024 по май 2026 он молчал; его
`autounattend` — образец. dockur/windows — docker, без ssh и оверлеев.
Packer (`rgl/windows-vagrant`) — инструмент вне Nix под BUSL; его список
ISO — образец. GitHub CI — решено владельцем: не нужно.

**Проверка:** в VM пример из репозитория самого GPUI открывает окно на WARP
(`is_software_emulated` в логе), `xa11y-windows` через мост видит его
дерево, скриншот QMP показывает окно. Так GPUI, UIA и мост проверены до
нашего кода — как велит правило «сначала пример платформы».

### 2. Демон: оболочка в ConPTY

Демон живёт, держит одну сессию с pwsh и отвечает на `molf.com --status`
и `--stop`. В срез входит ровно то, без чего этого нет.

- **Пути** — через `SHGetKnownFolderPath`, не переменными окружения (D207):
  настройки — `%APPDATA%\molf`; состояние, журнал, сокеты, замок, шимы —
  `%LOCALAPPDATA%\molf`. `windows.json` не в Roaming: он про мониторы этой
  машины. Проверки uid и 0700 — ACL профиля. Туда же — всё, что демон
  пишет для сессий: `claude-hooks.json`, `molf-hook.exe`, `bashrc` для Git
  Bash; не в `%TEMP%`, его чистят «Контроль памяти» и «Очистка диска»
  ([temp-cleanup.md](temp-cleanup.md) — так файлы уже пропадают на macOS).
- **Транспорт.** AF_UNIX через `uds_windows` (уже в `Cargo.lock`) — тот
  же код, готовность и `shutdown(SD_SEND)`, на котором держится порядок
  хуков. Ожидание — Windows-бэкенд за тем же API `wake` (`polling` с
  IOCP/AFD или WSAPoll с парой сокетов — выбирает спайк); Linux и macOS
  не трогаются: там один `poll`, а `polling` на epoll делал бы четыре
  вызова на каждое ожидание. Неблокирующее чтение по готовности обходит
  баг afunix.sys: блокирующий `recv` теряет закрытие пира. Отвергнуты:
  named pipes — DACL, захват имени, доступ по SMB, экземпляры вручную, нет
  half-close; `WSAEventSelect` навсегда делает сокет неблокирующим (ломает
  D110).
- **ConPTY.** Свои `conpty.dll` и `OpenConsole.exe` из NuGet
  `Microsoft.Windows.Console.ConPTY` (MIT), версия и хеш закреплены (решено
  владельцем 2026-10-16); системный — запасной путь для диагностики (у него
  нет `ConptyReleasePseudoConsole`, конец вывода приходит иначе). Так
  делают WezTerm, VS Code (`windowsUseConptyDll`), herdr: с 1.22 ConPTY
  пропускает VT приложения насквозь — OSC 7/133/9;9/8, kitty keyboard,
  мышь, 2026. Флаги: `GLYPH_WIDTH_GRAPHEMES`, без `INHERIT_CURSOR`; биты
  флагов из `portable-pty` не копировать — 0x8 сменил значение. После
  старта `ConptyReleasePseudoConsole`; конец вывода — `ERROR_BROKEN_PIPE`
  (как EIO); выход — handle процесса как waitable, код —
  `GetExitCodeProcess`; закрыть сессию — `ClosePseudoConsole`
  (`CTRL_CLOSE_EVENT` — как SIGHUP). Без Job с `KILL_ON_JOB_CLOSE` у
  сессий: он убил бы и `code .`, запущенный из шелла, — жёстче Unix.
- **Чтение ConPTY.** Вывод — пайп, а IOCP-бэкенд `polling` берёт только
  сокеты и waitable-handle. Варианты — overlapped `ReadFile` с событием как
  waitable или поток-читатель с `CancelSynchronousIo`; нужен дедлайн
  `AFTER_EXIT` (`pty.rs:239`) — выбирает спайк. `ClosePseudoConsole` не
  звать из потока-читателя: до 24H2 он виснет, пока вывод не вычерпан.
- **Жизнь демона.** Свой `CreateProcessW` с `DETACHED_PROCESS |
  CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB` и без наследования
  handle — это и замена `fds.rs` (std всегда наследует). Если job родителя
  (VS Code, Windows Terminal) запрещает breakaway — запуск вне job: WMI
  `Win32_Process.Create`, как herdr, или через Explorer `ShellExecute`, как
  Zed, — выбирает спайк; демон в чужом job, умирающий вместе с ним, молча
  не оставляется (DM5). Logoff демон не переживает — службы нет (как и на
  Linux без [server-service.md](server-service.md)). Единственность —
  `LockFileEx` на дальнем смещении: замки Windows обязательные, и запись
  D242 в том же файле должна остаться читаемой; `File::try_lock` из std
  лочит весь файл. Остановка, не зависящая от сборки (D242) и видная из
  ssh-сессии: событие `Local\` видно только в своей сессии, `Global\`
  требует привилегии — способ выбирает спайк, последний — `TerminateProcess`
  по pid из записи замка. Помощникам — `CREATE_NO_WINDOW`, детям ConPTY —
  стандартные handle `INVALID`, иначе унаследуют журнал демона.
- **Окружение сессии** — из реестра, заново при запуске каждой сессии
  (D266, как Windows Terminal с 1.18): поставил `claude` через winget —
  новая вкладка его видит без перезапуска molf. Начать с
  `CreateEnvironmentBlock(token, FALSE)`: чтение одних ключей `Environment`
  теряет `USERPROFILE`, `COMPUTERNAME`, `SystemRoot`, `ProgramFiles*`.
- **Оболочка по умолчанию:** `terminal.shell` → `pwsh.exe` →
  `powershell.exe` → `%COMSPEC%`; `SHELL` на Windows не читается (как VS
  Code и Zed).
- **`molf.com`** (решено владельцем 2026-10-16). Exe на Windows при сборке
  — консольный или оконный: у консольного с ярлыка рядом с окном
  открывается консоль, у оконного из терминала нет вывода, и оболочка его
  не ждёт. Поэтому файлов два: оконный `molf.exe` — для ярлыков, трея и
  автозапуска — и консольный `molf.com`, который `PATHEXT` ставит раньше
  `.exe`, когда в терминале набирают `molf`. `molf.com` отдаёт `--status`,
  `--stop`, `--pair`, `--devices` `molf-server`, а окно (`molf`, `molf
  DIR`) запускает и выходит. Так сделаны `devenv.com` у Visual Studio и
  `inkscape.com` у Inkscape. Отвергнуты: один консольный exe — консоль
  рядом с окном; один оконный с `AttachConsole` — вывод после приглашения
  оболочки, кода выхода нет; отдельный `molf-cli.exe` — другое имя
  команды, чем на Linux и macOS. Если Git Bash `molf.com` не найдёт
  (bash из MSYS ищет `.exe`) — запасной путь `AttachConsole` в `molf.exe`
  для флагов команд.

**Проверка:** в VM `end_to_end` и `sessions` (слой 1) зелёные; `molf.com
--status` и `--stop` из pwsh и cmd; тесты ConPTY, как у Windows Terminal:
создание и закрытие, точные байты, что ConPTY добавляет сам (пролог `CSI
c`, `?1004h`, `?9001h`) и что задержки на `CSI c` нет.

### 3. Окно со своим демоном

`molf.exe` собирается, поднимает свой демон (A1), открывает терминал;
`crates/live` получает модуль `win.rs` поверх `xa11y-windows` (xa11y — и
для Windows; процессы — Job Object, с оглядкой на breakaway демона; роли
снять заново дампом — терминал в UIA — Document; один стол —
`--test-threads=1`).

**Проверка:** слой 3 в VM — окно открывается, поднимает свой демон, эхо в
терминале видно через UIA и протокол; закрытие окна оставляет демон и
сессию (DM5).

### 4. Агенты и уведомления

- **Шим** — отдельный маленький `molf-shim.exe` (свой крейт, только
  `windows-sys`), решено владельцем 2026-10-16 (D270): демон кладёт его
  копии `claude.exe` и `codex.exe` в `%LOCALAPPDATA%\molf\shims`, а не
  ссылку на `molf-server.exe`. Запущенный exe Windows заменить не даёт, и
  шим-ссылка запирала бы `molf-server.exe`, пока работает хоть один агент;
  копию, занятую агентом, демон при обновлении отодвигает переименованием
  (переименовать запущенный exe можно, удалить — нет). Пока код шима не
  менялся, его хеш от сборки к сборке тот же и копит репутацию у Defender,
  как один `shim.exe` у Scoop. `exec` на Windows нет, шим запускает агента
  и ждёт. Обязательно: обработчик Ctrl+C, возвращающий
  TRUE (не `SetConsoleCtrlHandler(NULL)` — наследуется агенту); агент в job
  `KILL_ON_JOB_CLOSE | SILENT_BREAKAWAY_OK` через `CREATE_SUSPENDED`; код
  выхода целиком, 32 бита; настоящий CLI ищется самим по `PATH` и
  `PATHEXT` мимо себя, `.cmd` — по абсолютному пути (CVE-2024-24576). Так
  делают uv, Scoop, rustup, mise. Отвергнуты: `.cmd` — «Terminate batch
  job?» и разбор `%*`; `.ps1` — только PowerShell и политика выполнения.
  `run_pid` на Windows — pid шима; тест «must exec, not spawn»
  (`shim_tests.rs:167`) получает свой вариант для Windows.
- **Петля шимов.** На Unix её отличает от вложенного запуска то, что
  `exec` сохраняет pid (`shim.rs:81`). На Windows обе ситуации дают новые
  pid, и проверка «этот pid — мой предок» ломает запуск агента агентом в той
  же сессии (S7, D120): шим пропустит настоящий CLI и ответит 127. Признак
  — точная цепочка: родитель — процесс, выбранный в прошлый раз
  (`MOLF_SHIM_CHOSE`), дед — `MOLF_SHIM_PID`, и тот же argv. Таблица
  случаев — чужая обёртка, molf в molf, агент в агенте, `.cmd` из npm —
  спайк до кода.
- **Хуки.** `molf-hook.exe` — жёсткая ссылка или копия (symlink без
  Developer Mode не создать). Claude Code — exec-форма хука (`command` +
  `args`, без оболочки, с 2.1.139; у неё открытые баги с обратными
  слэшами в `args` — спайк, не факт). Codex на Windows зовёт хук строкой
  через `pwsh -NoProfile -Command` (или `%COMSPEC% /C`); путь с пробелом
  или кириллицей в профиле — частый случай, `plain_path` будет отказывать —
  спайк (`command_windows`, 8.3-имя).
- **Кто запущен и где.** Группы процессов нет: агент — верхний
  `claude.exe` / `codex.exe` в цепочке потомков оболочки (как herdr, а не
  «младший с консолью», как WezTerm — тот попадёт в git самого агента);
  `claude` из npm — `node.exe`, узнаётся по argv. argv и cwd — из PEB
  (`NtQueryInformationProcess`). Из той же цепочки — `Foreground.leader`
  (`process.rs:10`): вопрос при закрытии вкладки и текст Stop.
- **Интеграция оболочек.** PowerShell 7 и 5.1 — `-NoExit -Command <текст
  скрипта>`, как VS Code: текст, а не `. файл` (в 5.1 политика
  Restricted), и не `-EncodedCommand` (его блокируют антивирусы). cmd —
  `PROMPT` с OSC 133 и 9;9 в окружении pty (рецепт Windows Terminal; кода
  выхода не даёт). Git Bash — наш `bashrc`, cwd через `pwd -W`. Разбор OSC
  9;9 принимает голый путь `C:\…`. `Set-Location` cwd процесса не меняет —
  папка вкладки берётся только из интеграции.
- **Клавиши в ConPTY.** ConPTY 1.22 всегда просит win32-input-mode, а
  ghostty его не кодирует: Shift+Enter и одиночный Esc отдавать в этом
  формате, как `encode_windows_conpty_fallback` у herdr — спайк.
- **Уведомления** — путь GPUI плюс `IconUri` в тот же ключ. Сейчас
  `set_app_identity` зовётся только в тестах — без него на Windows ни
  одного уведомления. Звук GPUI зашит в «тихо»: `agent.sound` на Windows не
  выполнить. Клик доходит, пока процесс жив; после — нужен COM-активатор,
  не сейчас.
- **Defender и SmartScreen** — первым делом в срезе, спайком на чистом
  снапшоте без исключений: подписи нет (решено владельцем), и неподписанный
  `claude.exe`, запускающий `claude.exe`, — ровно то, к чему он
  придирается (эвристики «маскировки» и «перехвата через `PATH`»). Если
  бьёт — для Claude Code хуки без шима, через `CLAUDE_CODE_PLUGIN_DIRS`
  или `--settings`; у Codex такого пути нет, ему шим нужен всё равно.

**Проверка:** в VM `agents` (слой 1) с подменным агентом и приёмка
[sessions.md](../spec/sessions.md) про агентов в слое 3: статус, имя от
агента, вложенный запуск, вопрос при закрытии вкладки, уведомление.

### 5. Трей

`molf --tray` — отдельный процесс, его запускает демон (D104), как на
Linux и macOS. Свой `tray/windows.rs` на крейте `windows` (~200 строк,
сверяться с `tray-icon`): скрытое окно верхнего уровня, а не message-only
— иначе после перезапуска Explorer не придёт `TaskbarCreated`;
`SetForegroundWindow` до меню. Windows 11 прячет новые иконки в overflow,
и точка внимания (TR5) по умолчанию не видна — внимание несут уведомления.
Иконка по `SM_CXSMICON`, манифест PerMonitorV2. `NIF_GUID` привязан к пути
exe — сборки из разных worktree спорят. Отвергнут `tray-icon` целиком —
тянет `muda` и глобальные каналы.

**Проверка:** слой 3 — иконка в области уведомлений (UIA), меню, Open
window и Stop daemon; после перезапуска Explorer иконка возвращается;
приёмка [tray.md](../spec/tray.md).

### 6. Раскладка, окна, клавиатура, восстановление

Вкладки, сплиты, перетаскивание, отрыв в окно и возврат, `windows.json`,
буфер обмена (PRIMARY на Windows нет).

- **Клавиши.** Windows на Linux-слое, `secondary` = ctrl (архив D6, K8) —
  предпосылка писалась, когда Windows не планировался, перепроверить.
  Решено владельцем 2026-10-16: `ctrl-v` в терминале — вставка, как у
  Windows Terminal и Zed; программе клавиша возвращается строкой в
  `keymap.json`. AltGr приходит как ctrl+alt, мёртвые клавиши — разбор, как
  D133 на macOS. `NAMED_KEYS` сверить с `gpui_windows`.

**Проверка:** приёмки [windowing.md](../spec/windowing.md) и
[terminal.md](../spec/terminal.md) в слое 3.

### 7. Настройки и голос

Окно настроек, `settings.json`, `daemon.json`, `keymap.json` с перечиткой;
микрофон — `cpal` на WASAPI (собирается). Голос в слое 3 на Linux стоит на
`pw-loopback` — на Windows нужен свой источник звука в VM (вход QEMU из
файла или виртуальное устройство) — спайк.

**Проверка:** приёмки [settings.md](../spec/settings.md) и
[voice.md](../spec/voice.md) в слое 3.

### 8. Телефон

Демон слушает TLS на названных интерфейсах: интерфейсы —
`GetAdaptersAddresses` вместо `nix::ifaddrs`; `molf-tls` — без `mode` и
`AsRawFd`. Первый `listen` поднимает диалог брандмауэра Windows, а в
профиле сети Public входящие закрыты — сказать это человеку словами окна.

**Проверка:** `mobile-live` против демона в VM (проброс порта) и тесты сети
слоя 1.

### 9. Другие хосты

- `ssh` получает stdio от окна: на Unix — конец socketpair (`reach.rs:398`),
  на Windows — пайпы с переливкой.
- `ControlMaster` в Win32-OpenSSH нет (#405, открыт с 2016): каждая связь —
  новое рукопожатие. `SSH_ASKPASS` — `molf.exe` и
  `SSH_ASKPASS_REQUIRE=force`. Связь и заливка сервера — два `ssh`, пароль
  спросят дважды; заливка и `exec molf-server proxy` в одном `ssh` против
  кэша пароля Zed — сравнить в срезе.
- Сервер для Linux-хоста окно положить не может: рядом с Windows-окном его
  нет (D212). До [server-builds.md](server-builds.md) — вручную, как сейчас
  для хоста чужой платформы («Needs molf for …»).

**Проверка:** приёмка [remote.md](../spec/remote.md) в слое 3: окно в VM
ходит по ssh к демону на машине владельца.

### 10. Поставка и живая проверка

Без `nix build`: архив или установщик с `molf.exe`, `molf.com`,
`molf-server.exe`, `molf-hook.exe`, `molf-shim.exe`, `conpty.dll`,
`OpenConsole.exe`;
только x86_64. Без подписи (решено владельцем 2026-10-16): SmartScreen
при первом запуске просит «Подробнее → Выполнить в любом случае» — сказать
это в инструкции установки. Формат — zip, MSI или winget — выбирается в
срезе. Живая проверка на настоящем железе — решено: на машине, которую
найдёт владелец; пункт появится в «Ждут владельца», когда срез 9 проверен
на стенде.

## После порта

Решено владельцем 2026-10-16 (D269): `cargo xtask windows-live` запускается
вручную — когда трогаем Windows или по запросу, а не на каждую правку:
прогон долгий. Цена — Windows может тихо сломаться от правки общего кода
между прогонами; это принято.

## Не входит

Демон в WSL — [windows-wsl.md](windows-wsl.md). Windows как удалённый хост
по `ssh` (`molf-server proxy` за sshd с cmd или PowerShell) — потом.
Служба, переживающая logoff, — вместе с
[server-service.md](server-service.md). Windows 10 и ARM64 — нет.

## Спайки на стенде — `research/windows-<вопрос>/`

После среза 1, на Windows 11; каждый — до кода своего среза:

- **транспорт:** эхо p50/p99 через `polling` против WSAPoll, пробуждения в
  покое, блокирующая запись 1 МБ, 3000 закрытий подряд (каждый EOF виден),
  хук ×1000 (порядок), connect от другого пользователя и сессии, сокет
  после `TerminateProcess`, кириллица в пути, точность `wait(3 мс)` при
  тике 15,6 мс;
- **ConPTY:** байты OSC 7/133/9;9/8/2, `CSI >1u`, 2004, 1006, 1049, 2026
  через системный и NuGet-ConPTY; пролог и задержка на `CSI c`; чтение —
  overlapped или поток; Claude Code и Codex в pwsh — Shift+Enter, Esc,
  Ctrl+C, вставка, колесо; шторм ресайзов под TUI; что живёт после
  закрытия вкладки (`start /b`, `notepad`, игнорирующий `CTRL_CLOSE`);
- **демон:** запуск из окна, открытого из Explorer, Windows Terminal, VS
  Code и ssh — жив ли после закрытия окна, работает ли выход из job;
  остановка из ssh-сессии; `LockFileEx` по дальнему смещению и чтение
  записи; `CreateEnvironmentBlock` и `setx` между сессиями; cwd из PEB для
  pwsh, cmd, Git Bash;
- **шим и хуки:** таблица случаев петли; шим в pwsh 7, 5.1, cmd, Git Bash
  — найден первым, Ctrl+C, `$LASTEXITCODE`, сироты; exec-хук Claude с
  пробелом, кириллицей и обратными слэшами в пути, мигает ли консоль, мс на
  событие; цена pwsh на хук Codex, доходят ли `MOLF_*`, доверие после
  обновления; обновление molf, пока шим занят; Defender и SmartScreen на
  шим на чистом снапшоте;
- **окно:** GPUI на WARP с DirectComposition (запасной
  `GPUI_DISABLE_DIRECT_COMPOSITION`), RDP; toast — показ, замена, снятие,
  клик; трей после перезапуска Explorer; `molf` в pwsh, cmd и Git Bash —
  берётся ли `molf.com`; звук для голоса в VM.

## Где смотреть

| что | где |
|---|---|
| libghostty-vt на Windows | herdr `build.rs` (цель Zig для msvc, `static=ghostty-vt-static`), `vendor/libghostty-vt.patches.md`; Windows у них в превью, архив — `herdr.exe` со своим ConPTY |
| ConPTY в Rust | `references/alacritty/alacritty_terminal/src/tty/windows/conpty.rs`, `references/herdr/vendor/portable-pty/src/win/psuedocon.rs` (свой dll, sha256, `HERDR_WINDOWS_CONPTY=system`) |
| Тесты ConPTY | microsoft/terminal `src/winconpty/ft_pty/ConPtyTests.cpp`, `src/host/ut_host/VtIoTests.cpp` |
| Процессы и cwd | herdr `src/platform/windows.rs` (`process_cwd`, цепочки npm и Git Bash), WezTerm `mux/src/localpane.rs` и `procinfo` |
| AF_UNIX на Windows | WezTerm `wezterm-mux-server-impl/src/local.rs`, Zed `references/zed/crates/net/src/` (`smol::Async`) |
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
