# Windows

molf на Windows — тот же демон и то же окно, что на Linux и macOS, без
WSL: демон держит терминалы в псевдоконсолях ConPTY, окно — GPUI на
DirectX 11, трей — иконка в области уведомлений. Решено владельцем
2026-10-16 (D265, D269): Windows 11, x86_64, без подписи exe. Здесь — то,
чем Windows отличается; всё остальное — как в главах спеки. Стенд — TS11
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
начале файла остаётся читаемой. Logoff демон не переживает. Окно, у
запустившего которого нет консоли (Explorer, ярлык, трей), открывает первый
терминал в домашнем каталоге, а не в своей рабочей папке — System32 или
папке exe (D282, S5); из терминала — там, где набрали `molf`.

**WIN6. Остановка** (D277, DM4). SIGTERM на Windows — именованное событие
`Global\molf-{роль}-{pid}-leave` (роль — `daemon` или `tray`): процесс ждёт
его в своём потоке и уходит, как по `Shutdown`. `Global\` — чтобы его
видела ssh-сессия, а не только стол. Нет события — `TerminateProcess` по
pid из записи замка. Обе стороны — `molf_platform::process::leave` и
`on_leave`, те же, что шлют и ловят SIGTERM на Unix (D284).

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

**WIN13a. Ответ темой на OSC 4/10/11** (D283). «Расхождение»: на
стенде программа в сессии ответа не получает — `printf '\033]11;?\007'` и
`dd` в Git Bash под ConPTY читают пустоту (2026-10-18). Не выяснено, глотает
ли запрос ConPTY или ответ не доходит до `dd` через консольный ввод; два
теста `windows_afar.rs` о теме на Windows помечены `ignore`. Вопрос
владельцу: разбираться сейчас или жить без авто-темы программ на Windows.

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
снимает (`Hide`), клик — сессия в окне. Пробная заметка из настроек (C13)
идёт тем же toast, не заметкой Kit (`gui/notify.rs`, D284). Звук toast
остаётся в ведении уведомления; окно им не управляет и
своих звуков окно здесь не играет (`agent.sounds` и `agent.volume` не
исполняются, D380): в настройках — только «No sound» и «Notification
default», без ▶, файла и громкости. Имя или путь в настройке показывается
как «Notification default»; окно не ищет такой файл и не пишет, что он пропал.

**WIN18. Трей** (TR1). `molf --tray` — `Shell_NotifyIconW` на скрытом окне
верхнего уровня (не message-only: после перезапуска Explorer иконка
возвращается по `TaskbarCreated`), без `NIF_GUID` (он привязан к пути exe,
и сборки из разных worktree спорили бы). Клик — окно; меню —
`SetForegroundWindow` до `TrackPopupMenu`. Иконка — по `SM_CXSMICON`.
Демон просит трей уйти его событием (WIN6). Windows 11 прячет новую иконку
в overflow: точку внимания (TR5) тогда не видно, новости несут уведомления.

**WIN19. Сеть и хосты.** Интерфейсы для телефона — `GetAdaptersAddresses`
по имени из `Сетевых подключений` («Ethernet 2»); отказ TLS доходит до
телефона словами (`linger`). Помощь окна сопряжения называет брандмауэр и
путь к разрешению: он спрашивает при первом `listen` на каждом виде сети —
частной и общественной; «Allow» разрешает текущий вид, «Cancel» ставит на
него запрет, и больше Windows не спрашивает. `ssh`
— системный Win32-OpenSSH: без `ControlMaster` (его там нет, #405) — каждая
связь своё рукопожатие; stdio `ssh` — пара сокетов с переливкой. `ssh` и
прочие консольные программы окна и демона запускаются без своей консоли
(`CREATE_NO_WINDOW`): иначе Windows открывала бы на каждый `ssh` пустое окно
терминала поверх molf, и оно забирало бы клавиатуру. Вопрос `ssh` задаётся
`molf.exe` как askpass — оконной программой, чей ответ идёт в пайп `ssh`.

**WIN20. Голос** (V3). Микрофон — `cpal` на WASAPI, вход по умолчанию —
системный; разрешение на микрофон Windows даёт настольным программам без
вопроса, пока его не выключили в «Конфиденциальности». Запись из одних
нулей — то же `Silence`, что на Linux и macOS.

## Чего нет

- **Звук заметок.** GPUI на Windows зашит в «тихо», а свой проигрыватель
  окна (D380) здесь пуст: `agent.sounds` не исполняется. `PlaySoundW` в
  `gui/sound.rs` — когда владелец захочет звук.
- **Клик по toast после окна.** Доходит, пока процесс окна жив; после —
  нужен COM-активатор.
- **Запасные пути из job, запрещающего выход** (WIN5): WMI и
  `ShellExecute` не сделаны, пока такой job не встретился — у настоящих
  VS Code и Windows Terminal не замерено.
- **Сервер для Linux-хоста** окно с Windows положить не может (D212) — до
  [server-builds.md](../plan/server-builds.md) вручную. Без `ControlMaster`
  связь и заливка сервера спросят passphrase каждая; заливка на стенде не
  проверялась (сервер там уже лежит).
- **Не входит:** демон в WSL ([windows-wsl.md](../plan/windows-wsl.md));
  Windows как удалённый хост по `ssh` (`molf-server proxy` за sshd с cmd
  или PowerShell); служба, переживающая logoff (вместе с
  [server-service.md](../plan/server-service.md)); Windows 10 и ARM64.

Вопросы владельцу (в [плане](../plan/README.md#ждут-владельца)): подпись
exe — Smart App Control во включённом состоянии блокирует неподписанный
`molf.com` без обхода (D269 под сомнением; варианты — Azure Trusted Signing
около $10 в месяц или сертификат, MSIX через Store, или строка в README);
срок `--version` у шима — 3 с, холодный `claude.cmd` из npm на нагруженном
стенде однажды не уложился, и агенты остались без хуков до следующей
установки; ответ темой под ConPTY (WIN13a).

## Проверено

2026-10-18, общие наборы тестов. Тесты сессии, не завязанные на систему,
идут теперь и на Windows (`molf-session/src/tests/mod.rs`, программа в
терминале — `examples/probe.rs`): вывод, заголовок, OSC 7 и OSC 52, код
выхода и выход ровно один раз (DM8), ошибка запуска, размер и его смена,
оставленный ребёнок (DM10), тишина молчащей программы, ввод после выхода,
история, поиск, мягкий перенос, тема и цвета. На Windows ConPTY один раз
рисует пустой экран при старте — молчание проверяется после него.
`end_to_end` — один набор на обе системы (`tests/end_to_end/`), на Windows
добавились тесты самого хука: неполный адрес, мёртвый и зависший сокет,
незакрытый stdin, заголовок и полезная нагрузка. Хук против зависшего
демона на Windows выходит за 0,22 с. Первый запуск программы по новому
пути стоит там 2 с и больше, а пятнадцать тестов бок о бок на свежем стенде
растягивали каждый запуск до секунд: ссылка хука каждого стенда
прогревается до замеров, сборка `molf-shim` идёт до первого хука, тесты
набора — по одному. Слои 1 и 3 целиком (`windows-live layer`) — зелёные.

2026-10-18, после переноса вызовов ОС в `molf-platform` (D284): слои 1 и 3
снова зелёные на стенде целиком (`windows-live layer`); два теста темы в
`windows_afar.rs` — `ignore` (WIN13a). `molf-session`
`what_git_bash_runs_is_the_foreground` один раз из тринадцати упал с кодом
101 и пустым отчётом отделённой половины — нестабильность, причина не
найдена.

2026-10-17, на стенде TS11 (Windows 11 Enterprise evaluation 26H2, WARP),
со своей ConPTY 1.25.

- **Слой 1 по ssh** (`cargo xtask windows-live layer1`: clippy и `cargo
  test --workspace --exclude live --exclude xtask`) — зелёный целиком.
  - `molf-session` `tests_windows.rs` (ныне `tests/windows.rs`): вывод и код выхода целиком, размер и
    его смена, ввод, ответ на `CSI c`, окружение из реестра для следующей
    сессии (WIN10), повешение с job и отсрочкой (WIN9), передний план — в cmd и
    в Git Bash из процесса без консоли, и после `exec` оболочки (WIN12), Shift+Enter и Esc в
    PowerShell как клавиши (WIN13).
  - `molf-server`: сессии, список (папка из интеграции PowerShell 7,
    Windows PowerShell 5.1 и cmd, WIN11), экраны, медленный клиент, сеть
    с TLS и отказом телефону (WIN19), голос, настройки, рабочий стол;
    `end_to_end_windows.rs` (ныне `tests/end_to_end/windows.rs`) — шим, `.cmd`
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
  раскладке AltGr+Q даёт `@`, `^` и `e` — `ê`;
  `a_shortcut_opens_at_home` — ярлык с рабочей папкой System32, открытый
  Explorer, даёт первый терминал в профиле (WIN5); `settings` — окно настроек открывается кнопкой окна, выбор «Light»
  пишется в `settings.json` и показан выбранным, своя кнопка закрывает окно
  (C13, C14); `dictation_hears_the_microphone` — `ctrl-q` открывает микрофон звуковой
  карты VM (`hda-micro` с бэкендом `none`: пишет нули, на хосте ничего не
  звучит) и пилюля записи видна, второй `ctrl-q` — окно говорит «The
  microphone gave only silence…», то есть сэмплы пришли (WIN20).
- **Телефон по сети** (`windows-live phone`): демон стенда слушает на
  «Ethernet», QEMU пробрасывает порт на хост, ядро телефона (`molf-mobile`)
  спаривается по ссылке `molf --pair` с подменённым адресом. Без правила
  брандмауэра для `molf-server` спаривание не проходит; с правилом, какое
  делает «Разрешить», телефон открывает там терминал и видит своё `echo`
  (WIN19).
- **Другой хост** (`windows-live hosts`): окно стенда через системный
  Win32-OpenSSH (без `ControlMaster`) доходит до `sshd` хоста, `molf-server
  proxy` там поднимает демон, его сессия — в списке окна, строка,
  набранная в окне, выполняется там и возвращается (WIN19, RM4); хост с
  ключом под passphrase — вопрос листом окна, ответ, дальняя сессия в
  списке, и ни одного окна `ssh` на столе (`a_host_behind_a_passphrase`).
- **Job запускающего** (`molf-platform`): демон, запущенный из процесса в
  job с `KILL_ON_JOB_CLOSE`, переживает закрытие job, если тот выпускает
  (`BREAKAWAY_OK`), и уходит вместе с ним, если нет — запасной путь WIN5.
- **Clippy под Windows** — на стенде, в шаге `layer1` (`cargo clippy
  --workspace --exclude xtask --all-targets -D warnings`), чистый. С Linux
  `cargo xwin clippy` его не заменяет: `zig build` libghostty-vt для
  `windows-msvc` не находит заголовков MSVC (`stdlib.h`), раньше это прятал
  кеш сборки. Linux не изменился (`cargo test --workspace --exclude live`,
  `cargo xtask live`, clippy).

- **Поставка** (`cargo xtask windows-package`, A10c): release, zip, проба в
  столе — `molf` в cmd и в Git Bash (WIN2), окно, демон со своей ConPTY
  из папки поставки без `MOLF_CONPTY`, трей, `--stop`.
- **Поставка без подписи** (спайк вручную, D269): zip с пометкой интернета
  (`Zone.Identifier`, ZoneId=3), распакованный папкой zip Explorer, —
  пометка на каждом файле. Двойной клик по `molf.exe` — SmartScreen
  «Windows protected your PC», «More info» → «Run anyway», и окно, демон и
  ConPTY стартуют без новых вопросов; через `ShellExecute` из другой
  программы вместо SmartScreen — «Open File – Security Warning» с «Run»;
  `molf` из cmd не спрашивает ничего. Defender с защитой в реальном времени
  пропустил неподписанные `molf.exe`, `molf-server.exe`, `molf-shim.exe` вне
  исключений стенда. Smart App Control стенда — в режиме оценки; включённый
  (`VerifiedAndReputablePolicyState=1`) заблокировал `molf.com` из zip без
  кнопки «выполнить» — тот же файл и под другим именем; прочие exe zip и
  свежие сборки прошли: приговор облака по хешу, предсказать его нельзя.
- **Брандмауэр на столе** (спайк вручную, WIN19): демон окна, запущенного
  ярлыком, с `listen` на «Ethernet» вызывает «Do you want to allow public
  and private networks to access this app?» про `molf-server`. «Allow» у
  администратора без UAC ставит правило на текущий вид сети — Private или
  Public; на другом виде вопрос приходит снова. «Cancel» ставит правило
  Block на текущий вид, и следующий запуск уже не спрашивает.

Замеры по ходу: первый запуск программы по новому пути стоит Windows
0,6–1,6 с (`CreateProcess`, проверка образа), сам хук — 10 мс; ConPTY
молча глотает `CSI 27;2;13~` и понимает записи win32-input-mode; консоль
Cygwin под ConPTY не отображает эхом мышиные последовательности.

Не проверено (вживую у владельца, [план](../plan/README.md#ждут-владельца)): голос с настоящей речью
до распознавания (в VM только нули, ключа Gemini на стенде нет); вопрос
брандмауэра у пользователя без прав администратора; поставка на чужой машине и Smart App Control,
включённый самой Windows, а не ключом реестра.

Замер слоя 3: тест не может вывести окно вперёд ни одним вызовом API,
пока передний план держат панели оболочки (после перезапуска Explorer или
toast) — ни `SetForegroundWindow` (и с присоединённым вводом, и после Alt),
ни активацией или фокусом UIA; клик по заголовку окна выводит.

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

Ничего: в архиве Windows не планировался. Зона модификаторов — D6, K8
архива.
