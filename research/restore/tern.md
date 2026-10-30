# Как tern переживает выход из системы и перезагрузку

Разведка к шагу [plan/restore.md](../../docs/plan/restore.md) (D327).
Снято 2026-10-30 с Tern 0.9.5 (`2863c37`, `references/tern/`, только
бинарник). Общий разбор tern — в [`docs/references.md`](../../docs/references.md),
раздел «tern — закрытый конкурент»; передачу демона через `execve` и
`TDS9` в общих чертах здесь не повторяю, только путь «процессы умерли».

Метки: **факт** — видно в строках бинарника, во встроенном CHANGELOG, в
вшитых скриптах или в поведении tern, запущенного в песочнице (временный
`HOME`, без сети, без окна: демон и CLI `tern new|run|ls|capture|inspect`
работают и без окна); **вывод** — моё заключение.

## Коротко

- tern не держит программы через выход из системы и перезагрузку — он
  записывает **форму и картинку** на диск и пересобирает. Процессы умирают
  вместе с пользовательским менеджером; локальному демону своего
  systemd-юнита нет.
- После перезапуска демон поднимает сессии, вкладки, сплиты, папки и
  сжатый scrollback; в каждой панели — **свежая оболочка входа** в
  сохранённой папке. Обычные программы (`sleep`, vim, ssh, сборка) **не
  перезапускаются и не предлагаются** — от них остаётся только старый
  вывод.
- Агентов возвращает **автоматически, вписывая команду в оболочку**:
  `'<tern>' acp --resume '<агент>:<сессия>'` для чатов ACP (Claude Code,
  Codex, Copilot) и `omp --resume '<файл сессии>'` для своего агента omp.
  Id сессии сообщает **сама программа** через терминал — для ACP это
  `OSC 1337 SetUserVar=tern_acp_session`, демон запоминает его на панель.
  Хуков, чтения `~/.claude/projects` и шимов вокруг родного TUI нет:
  `claude`, запущенный как родной TUI (`command claude`), после
  перезагрузки не вернётся.
- Через выход из системы и загрузку сессии переносит «**Start at login**»
  (Settings › Sessions): XDG-автозапуск на Linux, Login Items на macOS
  запускают `tern daemon --login` без окна, тот читает
  `~/.local/state/tern/daemon.state`.

## 1. Что переживает перезагрузку и где лежит

**Файл состояния (факт, песочница).** Демон с сокетом по умолчанию
(`$XDG_RUNTIME_DIR/tern/daemon.sock`) пишет состояние на диск в
`$XDG_STATE_HOME/tern/daemon.state` (`~/.local/state/tern/daemon.state`) —
не рядом с сокетом в tmpfs `/run/user`, а в постоянный каталог. С явным
`--socket PATH` файл ложится рядом: `PATH.state`. Рядом с сокетом —
`daemon.prompt/<id панели>` (11 байт на панель, состояние native prompt) и
`daemon.sock.lock`. SQLite в этом пути не участвует: в песочнице ни одной
базы не появилось (факт); `stencil_sqlite` — для блоков SQLite, заметок и
прочего (вывод).

**Частота (факт, замер).** Пока в панели идёт вывод, файл обновляется
ровно раз в 10 секунд (14:15:15, :25, :35, :45); без изменений не
трогается вовсе. Значит, после внезапной потери питания пропадает до
10 секунд вывода (вывод).

**Формат (факт, `strings` + `xxd`).** Файл растёт: это цепочка записей с
меткой `TDS9`, в конце — завершающая `TDS9`. Каждая запись несёт новые
строки scrollback (сжатыми страницами, в открытом виде видны только
свежие строки — `HELLO`, приглашение) и **целиком** раскладку JSON:

```json
{"spaces":[{"id":4294967297,"name":"work","key":"bb11…"}],
 "tabs":[{"id":4294967298,"space":4294967297,"name":null,
          "root":{"Leaf":4294967299},"focus":4294967299,"zoomed":false}],
 "active":4294967298,
 "panes":[{"id":4294967299,"cwd":"/home/…/molf",
           "command":"sh -c 'echo HELLO; sleep 999'"}],
 "recent":[]}
```

Плюс на панель: программа и аргументы (`/bin/sh`, `-l`), личность
(`root`, `desktop`), стиль приглашения, JSON контекста приглашения (cwd,
venv, git — для native prompt) и строка `claude:abc-123`, если программа
сообщила сессию ACP. Поля сериализуемой панели в строках бинарника:
`screen`, `history`, `plugin`, `acp_session`, `limits`, `omp_restore`
(факт); в `tern inspect --json` у панели есть `omp_session_file` (факт).
Что запись — дельта scrollback, а не полный снимок, — вывод по росту
записей; как и когда цепочка сжимается, не видно.

**Что сохраняется, а что нет:**

| | Переживает? | Как |
|---|---|---|
| Сессии (spaces), вкладки, сплиты, фокус, zoom | да (факт) | JSON раскладки |
| Папка панели | да (факт) | последняя, о которой сообщила оболочка (OSC 7): у `bash` — `/etc` после `cd /etc`, у голого `sh` без интеграции — папка запуска |
| Scrollback и экран | да (факт) | последние 2 MiB сжатой истории на панель, 64 MiB всего, режутся самые большие (комментарий к `scrollback_lines`); `ESC[3J` и Clear освобождают |
| Переменные окружения | нет (вывод: в записи их нет, оболочка стартует как оболочка входа заново) | — |
| Команда, с которой панель **создана** (`tern new … -- CMD`) | хранится как метаданные (`"command"`), но **не запускается** (факт) | панель возвращается с `/bin/sh -l` |
| Программа, набранная в оболочке (`sleep 777`, vim, ssh) | нет (факт) | только её вывод в scrollback |
| Сессия ACP-чата, сессия omp | да (факт) | `acp_session`, `omp_restore`/`omp_session_file` |
| Окна и их сессии | да (факт, CHANGELOG 0.2.7: «windows reopen at launch») | окно хранит своё (`state.json`, вывод) |

## 2. Переживает ли демон выход из системы

**Локальный демон — нет (вывод из фактов).** Его запускает окно, юнита
нет. В песочнице `tern daemon --login` ушёл в фон новой сессией
(`setsid`: SID ≠ родителя) и переподчинился `systemd --user`, но остался
в cgroup того, кто его запустил
(`…/user@1000.service/app.slice/app-niri-….scope`) (факт). `systemd-run
--scope` в бинарнике есть, но только для лимитов ресурсов вкладки («can't
move this pane into the sandbox's scope») (факт). Значит, при выходе без
linger, когда останавливается `user@.service`, демон и все программы
умирают вместе с ним (вывод). linger для локального демона tern не
включает (факт: `loginctl enable-linger` встречается только в скриптах
удалённой службы).

**Start at login (факт).** CHANGELOG 0.8.4: «**Start at login** (Settings
› Sessions): your sessions come back when you log in, without opening a
window». Подпись в настройках: «The daemon starts when you log in, with
no window, and brings back the sessions it kept: an agent cut off
mid-turn (a crash, a power loss) picks up where it left off.» Механика:

- Linux — XDG-автозапуск: шаблон `[Desktop Entry] Type=Application
  Name=… Exec=… NoDisplay=true X-GNOME-Autostart-enabled=true`, запись
  через `.desktop.tmp`, логи «autostart entry written/removed» (факт);
  `Exec` — `tern daemon --login` (вывод по `tern --help`: «--login starts
  it in the background unless it runs, as Start at login does»).
- macOS — фоновый элемент Login Items: «the session daemon is now its
  Login Items background item» (0.5.0); ошибки «Tern's background items
  are off in System Settings › General › Login Items & Extensions»,
  «Needs Tern installed as an app: this build cannot run at login»
  (факт). Похоже на `SMAppService` (вывод).
- Windows — механизм не найден (ключа `CurrentVersion\Run` в строках
  нет); передачи демона там тоже нет (факт из общего разбора).
- Флаг в `settings.json` не хранится: tern спрашивает ОС («cannot read
  whether Tern starts at login») (факт).

`daemon --login` в песочнице (факт): «daemon state loaded count=1»,
«restoring daemon panes count=1», сессия `s2` вернулась с папкой и
командой в метаданных.

**Удалённые хосты — да, через systemd.** Это не локальный демон, а
`tern remote serve`. Вшитые юниты (факт, цитата с сокращениями):

```ini
# Tern's remote service for one user (root included): serves this user's own
# session daemon over QUIC …
# Written by `tern remote install --user` into the user's systemd
# directory; `loginctl enable-linger` starts it at boot without a login.
[Unit]
Description=Tern remote sessions (this user)
StartLimitIntervalSec=60
StartLimitBurst=10
[Service]
# Tern itself is the main process (never wrap it in sudo or a shell): a
# stop signals it, and it closes its sockets and exits.
Type=exec
ExecStart=@TERN@ remote serve --user@ARGS@
@ENV@
Restart=on-failure
RestartSec=2
# Bad arguments (exit status 2) do not fix themselves by restarting.
RestartPreventExitStatus=2
# The session daemon it starts, and so every shell, outlives the service: a
# stop signals only the service process. Nothing else holds its sockets
# (they are close-on-exec), so a restart listens again at once.
KillMode=process
TimeoutStopSec=10
[Install]
# A user's manager starts default.target (multi-user.target is the
# system's and never starts here).
WantedBy=default.target
```

Системный вариант `/etc/systemd/system/tern-remote.service` — то же с
`User=root`, `KillMode=process`, `UMask=0022`, `WantedBy=multi-user.target`
и комментарием «Users' session daemons outlive the service (as tmux
outlives sshd)» (факт). Скрипт установки по ssh (факт): если
`systemctl --user` не отвечает (нет logind-сессии) — `loginctl
enable-linger` и ожидание `/run/user/$uid`; после `enable --now` — снова
`enable-linger`, при отказе — предупреждение «stops Tern's service when you
log out there: `loginctl enable-linger` was refused (an administrator can
run it for you)»; на macOS — LaunchAgent
`~/Library/LaunchAgents/so.stencil.tern.remote.plist` через `launchctl
bootstrap gui/$uid`, без менеджера — `setsid … remote serve --user` с
предупреждением «with no service manager there, it won't start again
after a reboot». То есть на сервере сессии переживают **выход** (linger +
`KillMode=process`), а после **перезагрузки** служба стартует сама, а
сессии поднимаются из `daemon.state` тем же путём (вывод).

## 3. Возобновление агентов

**Кто сообщает id — сама программа (факт).** В бинарнике нет ни хуков
Claude Code, ни путей `~/.claude/projects`, ни `~/.codex/sessions`/
`rollout-` (факт: поиск пуст). Вместо этого:

- **ACP-чаты** (Claude Code, Codex, Copilot через `tern acp`). Процесс
  `tern acp` внутри панели печатает `ESC ] 1337 ; SetUserVar=tern_acp_session=<base64> BEL`
  (формат iTerm2) со значением `<агент>:<сессия>` (подсказка в строках:
  «which agent's session is …? (<agent>:<session>)») и очищает переменную
  при выходе («cannot clear the chat's session variable») (факт).
- **omp** сообщает файл своей сессии; поле панели `omp_session_file`
  (факт); канал — вероятно, Tern Surface Protocol (вывод).

**Как возвращает — вписывает команду в оболочку (факт, песочница).**
Проверено подделкой: в bash-панели `cd /etc; printf
'\033]1337;SetUserVar=tern_acp_session=Y2xhdWRlOmFiYy0xMjM=\007'; sleep 444`,
затем `kill -9` демона и `sleep`, затем новый демон. Панель вернулась в
`/etc` со старым выводом, а в свежей оболочке **сам набрался и
выполнился**:

```
[root@desktop:/etc]# '/…/tern' acp --resume 'claude:abc-123'
```

Это автоматически, без вопроса. Команда идёт в оболочку, а не вместо неё:
выход из агента возвращает в оболочку (вывод). С голым `/bin/sh` без
интеграции то же значение сохранилось в файле, но команда **не**
вписалась — вероятно, tern ждёт приглашения по OSC 133, которого `sh` не
шлёт (вывод).

Для omp — то же с `omp --resume '<файл>'` (факт: строка-шаблон `omp
--resume '…'`; CHANGELOG 0.3.1: «the shell now runs `omp --resume` on
that session, while an omp you had quit stays quit»). Рядом шаблоны
` --restore '` и ` --fork '`, а также `--resume "$1"` и
`--resume "$argv[2]"` — варианты для POSIX-оболочек и fish (факт); когда
выбирается `--restore`, не установлено — возможно, для хода, оборванного
посередине («an agent cut off mid-turn … picks up where it left off») (вывод).

**Точные команды.** `tern acp <agent> [--resume <session> | --fork
<session> | --continue | --sessions] [--model …] [--mode …] [--prompt …]
[--add-dir …]` (факт, usage). Дальше ACP-адаптер получает
`session/resume` или `session/load` (оба метода в строках, факт) и сам
поднимает агента — `@agentclientprotocol/claude-agent-acp@0.88.0`,
`codex-acp@2.1.1`, `github-copilot-cli --acp` (из общего разбора). Как
адаптер передаёт это в `claude --resume`, tern не касается (вывод).

**Какие агенты.** Возвращаются только те, что запущены через tern:
`claude`, `codex`, `copilot`, набранные в оболочке при включённой
настройке «Open agent commands as ACP chats» — интеграция оболочки
подменяет их функциями `_ksi_acp` → `"$TERN_ACP" acp --typed=<cli>`
(для zsh, bash, fish, PowerShell, xonsh; пользовательская функция или
алиас с тем же именем побеждает) (факт). Плюс omp («needs a recent omp»).
Родной TUI (`command claude`, `codex` при выключенной настройке), Hermes
(рисуется «словарём omp», но отдельной строки возобновления нет) — нет
(вывод из отсутствия строк).

**Ручки.** Отдельной настройки «возобновлять агентов» в `settings.rs` нет
(факт: из относящегося — только `agent_command` «What an agent block runs,
through the login shell (`omp`)», `scrollback_lines`, `confirm_close`).
Выключить можно косвенно: не включать ACP-чаты или звать `command claude`
(вывод). После восстановления окно показывает тост «The session daemon
restarted · omp sessions resumed · other panes restarted as shells»
(факт, строки).

**CHANGELOG о восстановлении (факт):**

- 0.1.1 — фоновый демон, «shells survive closing the window».
- 0.2.3 — «correct session resume for fish and PowerShell».
- 0.3.1 — передача демона без потери программ; «Fixed panes restored
  after an update or a daemon restart losing the omp transcript, the
  command that started it and the output of a command still running»;
  omp `--resume` в оболочке, «an omp you had quit stays quit».
- 0.5.0 — «Restart Tern and Restart to Update reopen your sessions».
- 0.7.0 — «chats resume after Tern restarts» (ACP), таймеры omp
  сохраняют время.
- 0.7.3 — «resumed long sessions no longer show a blank transcript».
- 0.8.0 — Windows: восстановление на медленных ПК; «Tabs and panes no
  longer disappear when all their programs end while no window is
  attached; they come back with fresh shells».
- 0.8.4 — Start at login; «omp: sessions resume after a crash, power loss
  or session daemon restart (needs a recent omp)»; устаревший демон
  перезапускается сам, «when no running program would be lost».
- 0.9.5 — «Shapes an outdated session daemon can't save no longer vanish
  silently».

## 4. Обычные программы

Ни перезапуска, ни предложения (факт, песочница): панель, созданная как
`sh -c 'echo HELLO; sleep 999'`, вернулась с `HELLO` в выводе и `/bin/sh
-l` в приглашении, хотя `"command"` в метаданных остался; `sleep 777`,
набранный в оболочке, не повторён. В строках есть кнопка «Restore pane»
на вышедшей панели (`tn-exit`) — она перезапускает оболочку, а не старую
команду (вывод). Из программ возвращаются только те, что сами
сообщили, как их продолжить.

## 5. Грабли, которые tern отметил сам

- Восстановленная панель теряла транскрипт omp, исходную команду и вывод
  ещё идущей команды (0.3.1).
- omp, запущенный руками в оболочке, не возвращался; и надо не
  возвращать тот, из которого вышли (0.3.1) — отсюда очистка переменной
  при выходе.
- Возобновление в fish и PowerShell требовало своего синтаксиса (0.2.3).
- Длинные возобновлённые сессии omp показывали пустой транскрипт (0.7.3).
- Вкладки исчезали, если все программы умерли без окна (0.8.0).
- Таймеры и «живые» части omp оставались пустыми после перезапуска (0.7.0).
- Окно, открытое раньше, чем поднялся демон на входе, показывало пустые
  заметки (0.3.0: «a daemon still starting at login»).
- Демон старой версии молча терял то, что не умел сохранить (0.9.5).
- `tern ~/project` при восстановлении добавлял лишнюю вкладку (0.4.5).

## Что из этого следует для molf (вывод)

- Канал «программа сама сообщает, как её продолжить» через
  последовательность в pty — тот же принцип, что OSC 7501 для статуса: не
  нужен хук на каждого агента. Но tern может себе это позволить, потому
  что `tern acp` и omp — его собственный код; для родного Claude Code и
  Codex такой последовательности нет, и у tern их родной TUI не
  возвращается. Нам, с родными TUI, id всё равно придётся добывать хуком
  или чтением транскриптов (см. соседние файлы этой папки).
- Вписывать команду в живую оболочку, а не запускать агента вместо
  оболочки, — дёшево и честно: выход из агента оставляет оболочку, папка
  и окружение входа на месте. Ждать приглашения (OSC 133) обязательно.
- Файл состояния — в `$XDG_STATE_HOME`, а не рядом с сокетом в
  `/run/user`, иначе перезагрузка сотрёт его вместе с tmpfs.
- Против выхода из системы tern ничего не делает, кроме автозапуска при
  входе; на сервере — systemd user unit + linger + `KillMode=process`.

## Повторить

```sh
S=/tmp/tern-re; mkdir -p $S/x $S/home
tar xzf references/tern/Tern-0.9.5-linux-x86_64.tar.gz -C $S/x
T=$S/x/tern/tern
strings -n 6 $T > $S/lin.txt
grep -n '^## 0\.' $S/lin.txt | head -3              # встроенный CHANGELOG
grep -n 'Start at login\|power loss\|stays quit' $S/lin.txt
grep -n 'tern_acp_session\|omp_restore\|omp --resume' $S/lin.txt
grep -n -A40 'remote serve --user@ARGS@' $S/lin.txt  # юниты systemd
grep -n -B2 -A2 'X-GNOME-Autostart' $S/lin.txt       # автозапуск

# песочница: свой HOME, сокет с коротким путём, без сети
E="env -i HOME=$S/home PATH=/run/current-system/sw/bin XDG_RUNTIME_DIR=$S/rt"
mkdir -p $S/rt $S/home/.config/tern     # путь сокета короче SUN_LEN!
echo '{"shell":"/run/current-system/sw/bin/bash"}' \
  > $S/home/.config/tern/settings.json   # bash шлёт OSC 7/133, голый sh — нет
$E unshare -rn $T daemon --login       # сокет $S/rt/tern/daemon.sock
$E $T new session s -- bash -l
$E $T ls --json                        # id панели
V=$(printf 'claude:abc-123' | base64)
$E $T run <id> "cd /etc; printf '\033]1337;SetUserVar=tern_acp_session=$V\007'; sleep 444"
sleep 12; ls -la $S/home/.local/state/tern/daemon.state   # раз в 10 с
kill -9 <pid демона> <pid sleep>       # «перезагрузка»
$E unshare -rn $T daemon --login
$E $T capture <id> --scrollback        # старый вывод + "tern acp --resume 'claude:abc-123'"
tail $S/home/.local/state/tern/logs/tern-daemon.log  # "restoring daemon panes"
```
