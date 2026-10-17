# Windows

molf на Windows — тот же демон и то же окно, что на Linux и macOS, без
WSL: демон держит терминалы в псевдоконсолях ConPTY, окно — GPUI на
DirectX 11, трей — иконка в области уведомлений. Решено владельцем
2026-10-16 (D265, D269): Windows 11, x86_64, без подписи exe. Здесь — то,
чем Windows отличается; всё остальное — как в главах спеки. План порта по
срезам — [plan/windows.md](../plan/windows.md), стенд — TS11
[testing.md](testing.md).

## Программы

**WIN1. Пять файлов в одной папке.** `molf.exe` — окно, трей, `--status` и
прочие команды; `molf.com` — то же, набранное в терминале; `molf-server.exe`
— демон и `proxy`; `molf-shim.exe` — шим агентов; `conpty.dll` и
`OpenConsole.exe` — своя ConPTY. Рядом `molf.png` — картинка уведомлений.
Все находят друг друга по своей папке (D202). Поставка — zip,
`cargo xtask windows-package` (A10c).

**WIN2. `molf.exe` оконный, `molf.com` консольный** (D279). Программа
Windows при сборке либо консольная, либо оконная. `molf.exe` — оконная:
с ярлыка, из трея и Explorer рядом с окном не открывается консоль.
`molf.com` — консольная, и `PATHEXT` ставит `.COM` раньше `.EXE`, так что
`molf` в pwsh и cmd — это он. Он запускает `molf.exe` с теми же
аргументами: команду (`--status`, `--stop`, `--pair`, `--devices`) — с
своими stdio, ждёт и отдаёт её код; окно — ждёт, пока оно не поднимется
(`WaitForInputIdle`) или `molf.exe` не выйдет сам, тогда его слово уже в
консоли, а код — его. Окну не даётся ни stdin, ни stdout, а stderr —
только если это консоль, не пайп. Git Bash ищет `.exe`: `molf.exe` для
команд и для ошибки «нет такой папки» сам цепляется к консоли родителя
(`AttachConsole`). Второй `molf`, отдающий запрос окну (A4), разрешает
процессу окна выйти вперёд (`AllowSetForegroundWindow`): иначе Windows
только мигнёт кнопкой на панели задач.

**WIN3. Иконка.** Ресурс №1 `molf.exe` — `assets/windows/molf.ico`
(`crates/molf/build.rs`, `embed-resource`): GPUI ставит его окнам и панели
задач, Explorer — файлу.

## Демон

**WIN4. Каталоги** (D277, D207). Через `SHGetKnownFolderPath`, не
переменные: настройки — `%APPDATA%\molf`; состояние, `windows.json`,
журнал — `%LOCALAPPDATA%\molf` (это машины, а не человека); сокеты, замок,
шимы, хуки — `%LOCALAPPDATA%\molf\run`, не `%TEMP%`, который чистит
«Контроль памяти». Права — ACL профиля.

**WIN5. Запуск и жизнь** (D277). Окно запускает демон своим
`CreateProcessW`: `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP |
CREATE_BREAKAWAY_FROM_JOB`, без наследования handle — ни консоли, ни
пайпов запускающего, вне его job (VS Code, Windows Terminal кладут
запущенное в свой). Job, запрещающий выход, — запуск внутри него и
предупреждение в журнале. Журнал демона — его stdout и stderr
(`SetStdHandle`), их получают трей и программы-помощники. Единственность —
`LockFileEx` на дальнем байте `daemon.lock`: запись `pid сборка` (D242) в
начале файла остаётся читаемой. Logoff демон не переживает.

**WIN6. Остановка** (D277, DM4). SIGTERM на Windows — именованное событие
`Global\molf-{роль}-{pid}-leave` (роль — `daemon` или `tray`): процесс ждёт
его в своём потоке и уходит, как по `Shutdown`. `Global\` — чтобы его
видела ssh-сессия, а не только стол. Нет события — `TerminateProcess` по
pid из записи замка.

**WIN7. Транспорт** (D274). AF_UNIX через `uds_windows` — тот же сокет,
готовность и полузакрытие, что на Unix. Ожидание — `WSAPoll`; будильник
соединения — пара AF_UNIX-сокетов вместо пайпа (`socketpair` на Windows
нет: слушатель на свежем пути во временном каталоге живёт до приёма
второго конца). Чтение неблокирующее, по готовности.

## Сессия

**WIN8. ConPTY** (D275). Своя `conpty.dll` и `OpenConsole.exe` из NuGet
`Microsoft.Windows.Console.ConPTY` 1.25.260930003 (пин и хеш —
`vendor/fetch-conpty.sh`), рядом с программой или в `MOLF_CONPTY`;
`MOLF_CONPTY=system` и отсутствие своей — системная. Выбирается при
старте демона, до того как его окружение станет реестровым (WIN10): в
реестре `MOLF_CONPTY` нет. С 1.22 ConPTY
пропускает VT программы насквозь: OSC 7/133/9;9, kitty keyboard, мышь,
2026. Флаг `GLYPH_WIDTH_GRAPHEMES`. Сразу после старта —
`ConptyReleasePseudoConsole`: конец вывода — `ERROR_BROKEN_PIPE`, как EIO.
Чтение — поток; то, что пережило программу и держит консоль (`start /b`),
обрывается закрытием псевдоконсоли через `AFTER_EXIT` после выхода (DM10).

**WIN9. Процессы сессии и повешение** (D275, D276). Программа создаётся
приостановленной, кладётся в job сессии — он никого не убивает при
закрытии и выпускает просящих — и только потом идёт. Закрытие сессии —
`ClosePseudoConsole` (`CTRL_CLOSE_EVENT` всем подключённым) вне потока
чтения; через 5 с — срок, который Windows сама даёт обработчику, —
консольные программы, оставшиеся в job, завершаются. Оконные (`code .`,
`notepad`) остаются, как на Unix отцепившиеся от терминала. Создание
псевдоконсоли и любые запуски через `std::process::Command` в том же
процессе идут под одним замком (`molf_session::spawn_guard`): концы пайпов
ConPTY наследуемые, пока программа сессии не стартовала.

**WIN10. Окружение** (D266). Не демона, а человека — из реестра, заново на
каждую сессию (`CreateEnvironmentBlock`): поставленное через winget видно
новой вкладке без перезапуска molf. Сверху — переменные molf и `PATH` с
шимами первыми. Окружение окна и демона в сессию не попадает.

**WIN11. Оболочка по умолчанию** — `terminal.shell`, иначе `pwsh.exe`,
`powershell.exe`, `%COMSPEC%`; `SHELL` не читается. Интеграция:
PowerShell 7 и 5.1 — `-NoExit -Command <текст shell/molf.ps1>` (текст,
не файл: политика 5.1 не запускает `.ps1`), который оборачивает prompt в
OSC 133 A/B/D и 9;9; cmd — `PROMPT` с OSC 9;9 и 133 A перед своим
(кода выхода cmd не даёт); Git Bash — тот же `bashrc`, что на Linux.
Папка вкладки на Windows — только из интеграции: `Set-Location` папку
процесса не меняет. Разбор OSC 9;9 и 7 принимает `C:\…`, `/C:/…`, `C:/…`,
`/c/…` и путь в кавычках.

**WIN12. Кто в сессии** (D278). Группы процессов и переднего плана на
Windows нет. Передний план — верхний потомок оболочки
(`CreateToolhelp32Snapshot`; pid, переиспользованный младшим процессом,
не считается потомком); argv и папка — из PEB. Лаунчеры Git for Windows
(`bin\sh.exe`, `bin\bash.exe`, `git-bash.exe`) пропускаются. Программу,
которую MSYS-bash запустил `exec` и которая потому выпала из дерева, видно
по списку процессов консоли сессии (`AttachConsole` + `GetConsoleProcessList`
— демон для этого без своей консоли).

**WIN13. Клавиши в ConPTY.** ConPTY превращает прочитанное обратно в
записи клавиш, и наследственные байты теряют клавишу: Shift+Enter — `\r`,
как Enter; одиночный `ESC` — начало последовательности. Эти две клавиши,
когда движок закодировал их по-старому, уходят записями win32-input-mode
(`CSI Vk;Sc;Uc;Kd;Cs;Rc _`, `molf-session/src/pty/keys.rs`, как у herdr);
программа, попросившая kitty keyboard или modifyOtherKeys, получает
движковое.

## Агенты

**WIN14. Шим** (D270). `molf-shim.exe` — свой маленький exe; демон кладёт
его копии `claude.exe` и `codex.exe` в каталог шимов, настройки копии —
`.shim` рядом. `exec` нет: шим ищет настоящий CLI по `PATH` и `PATHEXT`
мимо себя (`.cmd` из npm — по полному пути), запускает его в job
`KILL_ON_JOB_CLOSE | SILENT_BREAKAWAY_OK`, ждёт и отдаёт код целиком
(32 бита); Ctrl+C сам не обрабатывает. `run_pid` — pid шима: он живёт ровно
столько, сколько агент.

**WIN15. Хуки.** `molf-hook.exe` — жёсткая ссылка на `molf-server.exe` (или
копия) в каталоге хуков. Claude Code зовёт его в exec-форме, Codex — строкой
через `%COMSPEC% /C`; путь с пробелом Codex получает 8.3-именем.

## Окно и трей

**WIN16. Клавиши** (K8). Windows — на слое Linux, `secondary` — ctrl;
сверху `keymaps/default-windows.json`: `ctrl-v` в терминале — вставка, как
у Windows Terminal; программе клавиша возвращается строкой в `keymap.json`.
PRIMARY нет: `terminal.primary_selection` на Windows не показывается.
Символ, который раскладка даёт с ctrl+alt (AltGr), и мёртвые клавиши
терминал не берёт как клавишу (`prefer_character_input` у GPUI): символ
приходит текстом через обработчик ввода. Вкладка, отпущенная вне окна,
ложится в окно, которое Windows называет под указателем
(`WindowFromPoint`), а новое окно сдвигается на дисплей (D281).

**WIN17. Уведомления** (D280). Заметка об агенте — toast оболочки через
GPUI: `set_app_identity("molf.app", "molf")` регистрирует AppUserModelID в
`HKCU`, `IconUri` там же — `molf.png` рядом с программой. Тег — сессия:
новая заметка заменяет её прежнюю, увиденная или закончившаяся сессия свою
снимает (`Hide`), клик — сессия в окне. Звука у GPUI на Windows нет
(`agent.sound` не исполняется).

**WIN18. Трей** (TR1). `molf --tray` — `Shell_NotifyIconW` на скрытом окне
верхнего уровня (не message-only: после перезапуска Explorer иконка
возвращается по `TaskbarCreated`), без `NIF_GUID` (он привязан к пути exe,
и сборки из разных worktree спорили бы). Клик — окно; меню —
`SetForegroundWindow` до `TrackPopupMenu`. Иконка — по `SM_CXSMICON`.
Демон просит трей уйти его событием (WIN6). Windows 11 прячет новую иконку
в overflow: точку внимания (TR5) тогда не видно, новости несут уведомления.

**WIN19. Сеть и хосты.** Интерфейсы для телефона — `GetAdaptersAddresses`
по имени из `Сетевых подключений` («Ethernet 2»); отказ TLS доходит до
телефона словами (`linger`). Помощь окна сопряжения называет брандмауэр:
он спрашивает при первом `listen`, а сеть Public не пускает никого. `ssh`
— системный Win32-OpenSSH: без `ControlMaster` (его там нет, #405) — каждая
связь своё рукопожатие; stdio `ssh` — пара сокетов с переливкой.

## Проверено

2026-10-17, на стенде TS11 (Windows 11 Enterprise evaluation 26H2, WARP),
со своей ConPTY 1.25.

- **Слой 1 по ssh** (`cargo xtask windows-live layer1`: `cargo test
  --workspace --exclude live --exclude xtask`) — зелёный целиком.
  - `molf-session` `tests_windows.rs`: вывод и код выхода целиком, размер и
    его смена, ввод, ответ на `CSI c`, окружение из реестра для следующей
    сессии (WIN10), повешение с job и отсрочкой (WIN9), передний план — в cmd и
    в Git Bash из процесса без консоли (WIN12), Shift+Enter и Esc в
    PowerShell как клавиши (WIN13).
  - `molf-server`: сессии, список (папка из интеграции PowerShell 7,
    Windows PowerShell 5.1 и cmd, WIN11), экраны, медленный клиент, сеть
    с TLS и отказом телефону (WIN19), голос, настройки, рабочий стол;
    `end_to_end_windows.rs` — шим, `.cmd`
    в духе npm с пробелом и кавычкой в пути, exec-хук Claude и строка
    Codex через `%COMSPEC% /C` (WIN14, WIN15).
  - `molf-mobile` `tests/core.rs` — ядро телефона против демона на Windows
    по TLS на loopback; `molf-client` `reach` — `ssh` с подменой `.cmd`
    (WIN19); `molf-platform`, `molf-keymap` (слой Windows, WIN16),
    `molf-settings`.
- **Слой 3 на столе** (`windows-live layer3`, `live::win`, по одному):
  `smoke` — окно поднимает свой демон вне своего job, эхо видно и по
  протоколу, и в UIA, клавиши через `SendInput` доходят до cmd, `molf.com
  DIR` открывает окно в работающем, `mode con` видит размер окна,
  `molf.com --status`/`--stop` отвечают и останавливают; `two_at_once`;
  `restore` — `TerminateProcess` окна оставляет демон и `ping` в сессии,
  падение демона уводит `ping` (WIN9); `tray` — помощник ребёнок демона,
  иконка добавлена, `"tray": false` убирает его без перезапуска;
  `agent` — подменный `claude.cmd` за шимом: имя из промпта, состояние,
  заголовок, конец; `an_agent_waiting_out_of_sight_is_a_toast` — агент во
  вкладке в фоне ждёт: toast с именем сессии есть в истории уведомлений
  оболочки, конец агента его снимает (WIN17); `layout_and_paste` —
  вкладка, сплит, отрыв вкладки в окно и его закрытие клавишами слоя
  Windows, `ctrl-v` вставляет буфер (WIN16); `tray` дополнен: после
  перезапуска Explorer иконка добавлена снова, меню из трёх строк, Open
  window поднимает окно вперёд, Stop daemon останавливает демон;
  `a_tab_dragged_out_and_back` — вкладка мышью в новое окно с тем же
  процессом и обратно; `altgr_and_dead_keys_of_another_layout` — в немецкой
  раскладке AltGr+Q даёт `@`, `^` и `e` — `ê`.
- **Job запускающего** (`molf-platform`): демон, запущенный из процесса в
  job с `KILL_ON_JOB_CLOSE`, переживает закрытие job, если тот выпускает
  (`BREAKAWAY_OK`), и уходит вместе с ним, если нет — запасной путь WIN5.
- **С Linux**: `cargo xwin clippy --target x86_64-pc-windows-msvc
  --workspace --exclude xtask --all-targets -D warnings` чистый; Linux не
  изменился (`cargo test --workspace --exclude live`, clippy).

- **Поставка** (`cargo xtask windows-package`, A10c): release, zip, проба в
  столе — `molf` в cmd и в Git Bash (WIN2), окно, демон со своей ConPTY
  из папки поставки без `MOLF_CONPTY`, трей, `--stop`.

Замеры по ходу: первый запуск программы по новому пути стоит Windows
0,6–1,6 с (`CreateProcess`, проверка образа), сам хук — 10 мс; ConPTY
молча глотает `CSI 27;2;13~` и понимает записи win32-input-mode; консоль
Cygwin под ConPTY не отображает эхом мышиные последовательности.

Не проверено (план, [windows.md](../plan/windows.md)): голос (звука в VM
нет); телефон по настоящей сети и брандмауэр; хосты через настоящий
Win32-OpenSSH; SmartScreen; поставка на чужой машине.

Замер слоя 3: тест не может вывести окно вперёд ни одним вызовом API,
пока передний план держат панели оболочки (после перезапуска Explorer или
toast) — ни `SetForegroundWindow` (и с присоединённым вводом, и после Alt),
ни активацией или фокусом UIA; клик по заголовку окна выводит.

## Из архива

Ничего: в архиве Windows не планировался. Зона модификаторов — D6, K8
архива.
