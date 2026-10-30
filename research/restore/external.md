# Как другие переживают выход из системы и перезагрузку

Разведка к шагу [plan/restore.md](../../docs/plan/restore.md) (D327).
Собрано 2026-10-30. Метки: **факт** — из документации или исходников
(ссылка рядом); **вывод** — моё заключение или память, не проверенная
здесь по источнику.

Коротко. Путей два, и все зрелые инструменты комбинируют их:

- **А. Не дать процессам умереть.** Работает против выхода из системы
  (linger, служба, отдельный scope), против перезагрузки — нет. Ни на
  одной платформе пользовательский процесс не переживает перезагрузку.
- **Б. Записать «форму» и пересобрать.** Раскладка, cwd, иногда экран и
  команда. Процессы заново; «продолжение работы» получается только у
  программ, которые умеют продолжать сами (vim-сессия, `claude --resume`).
  Почти все запускают старую команду не сразу, а по согласию или по
  белому списку.
- **В. Агенты продолжают сами.** У всех заметных CLI-агентов 2026 года есть
  `--resume <id>`. Трудная часть — узнать id. Агентные мультиплексоры
  (herdr, cmux) пришли к одному решению: хук агента сообщает id в сокет
  мультиплексора, тот запоминает, после перезапуска запускает
  `<агент> --resume <id>` в сохранённом cwd. Без хука — обычная оболочка.

---

## А. Процессы живут через выход из системы

### Linux / systemd

- **факт.** `KillUserProcesses=` в `logind.conf`: «whether the processes of
  a user should be killed when the user logs out». Upstream-умолчание —
  `yes` (с systemd 230, 2016), и там же: «setting KillUserProcesses=yes
  will break tools like screen(1) and tmux(1)», если их не вынести из
  scope сеанса — пример в `systemd-run(1)`.
  <https://www.freedesktop.org/software/systemd/man/latest/logind.conf.html>,
  <https://lwn.net/Articles/690166>
- **факт.** Fedora предлагала принять upstream `yes`:
  <https://fedoraproject.org/wiki/Changes/KillUserProcesses_by_default>.
  **вывод (память):** большинство дистрибутивов (Debian, Ubuntu, Arch,
  NixOS — `services.logind.killUserProcesses = false`) собирают с `no`;
  проверять на конкретной машине `loginctl show-logind -p KillUserProcesses`
  или чтением `logind.conf`.
- **факт.** Даже при `KillUserProcesses=no` есть второй убийца:
  `user@.service` гасится после конца последнего сеанса, если нет linger.
  `loginctl enable-linger`: «a user manager is spawned for the user at boot
  and kept around after logouts. This allows users who are not logged in to
  run long-running services».
  <https://www.freedesktop.org/software/systemd/man/latest/loginctl.html>
- **факт (наш замер, DM13 в [spec/daemon.md](../../docs/spec/daemon.md)):** на
  NixOS/systemd 260 через 10 с после последнего сеанса гаснет `app.slice`,
  сторожа molf получают `SIGTERM`. То есть у нас решает именно linger, а
  не `KillUserProcesses`.
- **факт.** tmux в сборке с systemd сам переносит себя в transient scope
  `tmux-spawn-<uuid>.scope` через `StartTransientUnit`
  (`compat/systemd.c`). Это спасает от `KillUserProcesses=yes`, но не от
  остановки `user@.service` без linger — сторонний разбор прямо советует
  `enable-linger`.
  <https://mirrors.root.sx/NetBSD/NetBSD-current/src/external/bsd/tmux/dist/compat/systemd.c>,
  <https://docs.gascity.com/reference/tmux-agent-slice>,
  спор о том, вправе ли демон «убегать» из scope:
  <https://github.com/tmux/tmux/issues/428>
- **вывод.** Для Linux «пережить выход» = linger (+ отдельный scope, если
  у пользователя `KillUserProcesses=yes`). Linger включается без root
  только при разрешении polkit (`org.freedesktop.login1.set-self-linger`;
  по умолчанию на многих системах разрешено активному сеансу — проверить).
  Это ровно то, что наш [plan/server-service.md](../../docs/plan/server-service.md)
  уже называет.

### macOS / launchd

- **факт (старое, Apple TN2083).** Типы сеансов launchd: `Aqua` (GUI),
  `StandardIO`, `Background`; по умолчанию агент из `LaunchAgents` грузится
  в `Aqua`. Per-user службы при выходе останавливаются и отменить выход не
  могут; процесс, который сам демонизировался, выход переживать может.
  <https://developer.apple.com/library/ios/technotes/tn2083/_index.html>,
  <https://lists.macosforge.org/pipermail/launchd-dev/2008-March/000236.html>
- **факт (2015, launchd-dev).** `LimitLoadToSessionType=Background` для
  агента из домашнего каталога не поддерживается («Service cannot load in
  requested session»); обходной путь — `launchctl bootstrap user/<uid>` из
  Aqua-агента после входа: живёт после выхода, но до входа не стартует.
  <https://lists.macosforge.org/pipermail/launchd-dev/2015-November/001176.html>
- **факт.** LaunchDaemon (`/Library/LaunchDaemons`, системный домен) живёт
  независимо от входа, но ставится с root и запускается от root или от
  `UserName` — без доступа к GUI-сеансу, связке ключей входа, TCC
  пользователя. **вывод:** для molf это не путь — микрофон, трей и TCC
  нужны в сеансе пользователя.
- **вывод.** На macOS надёжного «пережить выход» для пользовательского
  процесса нет; поведение `nohup`/`setsid` из Terminal между версиями
  менялось (2012: LaunchDaemon убит на Lion с кодом 143,
  <https://lists.macosforge.org/pipermail/launchd-dev/2012-May/001012.html>).
  Выход из системы на Mac — редкий сценарий; перезагрузка (обновления) —
  частый. Значит, macOS целиком на пути Б.

### Windows

- **факт.** Выход из системы завершает все процессы сеанса пользователя;
  задача планировщика «Run whether user is logged on or not» работает без
  входа, но требует сохранённого пароля (S4U — без сети) и запускается не
  в интерактивном сеансе.
  <https://devblogs.microsoft.com/oldnewthing/?p=23243>,
  <https://www.edugeek.net/forums/topic/207860-scheduled-task-issue/>
- **факт.** Службы живут в сеансе 0 и с Vista не имеют доступа к рабочему
  столу пользователя (Session 0 isolation).
  <https://learn.microsoft.com/en-us/windows/win32/services/interactive-services>
- **вывод (память).** ConPTY из службы работает — так устроен sshd
  Win32-OpenSSH; то есть «демон-служба держит pty» технически возможен, но
  это установка с правами администратора и процессы от имени службы, а не
  пользователя. Для molf (установка без админа, WIN5 в
  [spec/windows.md](../../docs/spec/windows.md)) — путь Б.
- **факт.** «Restart apps»: если включено «Automatically save my restartable
  apps and restart them when I sign back in», Windows после перезагрузки или
  повторного входа заново запускает программы, вызвавшие
  `RegisterApplicationRestart`.
  <https://learn.microsoft.com/en-us/answers/questions/1661217/how-to-enable-my-app-as-restartable-app-does-wer-p>,
  <https://www.elevenforum.com/t/turn-on-or-off-automatically-restart-apps-when-sign-back-in-windows-11.5176/>
  **вывод:** это дешёвый способ поднять окно molf после обновления Windows
  без автозапуска; сам по себе он ничего не восстанавливает.

### Что делают удалённые инструменты

- **tmux / screen** — классика «процессы живут, клиент отсоединился»; через
  перезагрузку — ничего без плагинов (см. Б).
- **mosh** — **факт:** переживает сон и смену сети, состояние живёт в
  процессе `mosh-server` (<https://mosh.org/>). **вывод:** перезагрузку
  сервера не переживает; отсоединиться и подключиться с другого клиента не
  умеет — для этого mosh+tmux.
- **VS Code Remote / code-server** — **факт (исходник `references/vscode`):**
  сервер держит pty-процессы, пока клиент отключён, до
  `ReconnectionGraceTime = 3 * 60 * 60 * 1000` (3 ч,
  `src/vs/base/parts/ipc/common/ipc.net.ts`). Через закрытие окна или
  выход — путь Б: `terminal.integrated.persistentSessionReviveProcess`
  (`onExit` по умолчанию, `onExitAndWindowClose`, `never`): «the previous
  terminal session contents/history should be restored and processes be
  recreated». Пересоздаётся тот же `shellLaunchConfig` в сохранённом cwd,
  старый буфер (`persistentSessionScrollback`, по умолчанию 100 строк)
  подаётся как `initialText`, а под ним жирная плашка **«History
  restored»** (`src/vs/platform/terminal/node/ptyService.ts`,
  `_reviveTerminalProcess`). Оговорка в самой настройке: «Time to persist
  the session during shutdown is limited, so it may be aborted».
- **Claude Code `--bg` (supervisor)** — **факт:**
  <https://code.claude.com/docs/en/agent-view.md>: «Shutting down or
  restarting your machine stops running background sessions». После
  перезагрузки сессии с прогрессом за 48 ч показаны как failed, старше —
  stopped «ended while the background service was off»; «Attaching or
  replying restarts them from their saved conversation» — то есть по
  действию человека, не сами. Сон переживают. Состояние —
  `~/.claude/daemon/roster.json`, `~/.claude/jobs/<id>/state.json`. Про
  выход из системы страница молчит.

---

## Б. Записать и пересобрать

### tmux-resurrect + tmux-continuum

- **факт.** Сохраняет: все сессии, окна, панели и их порядок, точную
  раскладку (и zoom), cwd каждой панели, активные/альтернативные
  окна/панели, сгруппированные сессии; по желанию — содержимое панелей и
  сессии vim/nvim. Клавиши `prefix C-s` / `prefix C-r`.
  <https://github.com/tmux-plugins/tmux-resurrect>
- **факт.** Программы: по умолчанию заново запускаются только `vi vim nvim
  emacs man less more tail top htop irssi weechat mutt`. Расширение —
  `@resurrect-processes`: `~` — совпадение подстрокой, `->` — чем
  запускать при восстановлении, `*` — сохранить аргументы; `':all:'` —
  всё, и документация прямо предупреждает: «tmux-resurrect can not know
  which programs take which context». Подводные камни: сохраняется полная
  строка процесса (`/usr/bin/ruby .../rails server`), без `~` не
  совпадает; npm/gulp сохраняются без аргументов; стратегии — отдельные
  скрипты на программу (vim: `@resurrect-strategy-vim 'session'` →
  `vim -S`; mosh-client).
  <https://github.com/tmux-plugins/tmux-resurrect/blob/master/docs/restoring_programs.md>
- **факт.** Как перезапускает: **вывод (память):** набирает команду в
  оболочке панели через `send-keys` — команда видна в истории оболочки, и
  после её выхода остаётся оболочка.
- **факт (continuum).** Сохранение каждые 15 минут, только пока включена
  строка состояния (тема, переписавшая `status-right`, ломает
  автосохранение); `@continuum-restore 'on'` — восстановление
  **исключительно при старте сервера tmux**; отдельно — автозапуск tmux при
  загрузке. <https://github.com/tmux-plugins/tmux-continuum>
- **вывод.** Главные уроки: (1) белый список вместо «перезапусти всё»;
  (2) 15-минутный интервал теряет до 15 минут — у нас демон знает изменения
  сразу, писать можно по событию; (3) идентификация программы по строке
  процесса хрупкая — у агентов лучше спрашивать id, а не угадывать argv.

### Zellij

- **факт.** Сохраняет раскладку (вкладки, панели, их порядок) и команду в
  каждой панели в кэш **каждую секунду**; файл — человекочитаемый KDL,
  его можно править и загрузить как `zellij --layout`. Опции:
  `session_serialization`, `pane_viewport_serialization` (экран),
  `scrollback_lines_to_serialize` (0 — весь), `post_command_discovery_hook`
  (переписать распознанную команду, например убрать `sudo`; «can sometimes
  be inaccurate», если команда под обёрткой).
  <https://zellij.dev/documentation/session-resurrection.html>
- **факт.** Команды не запускаются сами: панель показывает
  **«Waiting to run: <команда>»** и подсказку **«<ENTER> run, <ESC> drop to
  shell, <Ctrl-c> exit»** (`zellij-server/src/panes/terminal_character.rs`;
  e2e-снимок `quit_and_resurrect_session.snap` — «Waiting to run: top»).
  Обоснование в документации — защита от `rm -rf`. `--force-run-commands`
  при attach запускает сразу. ESC открывает оболочку в cwd команды
  (PR #2872). После выхода команды панель остаётся:
  «[ EXIT CODE: 42 ] <ENTER> re-run, <ESC> drop to shell, <Ctrl-c> exit».
- **вывод (память).** Воскрешение ручное: `zellij ls` показывает умершие
  сессии как «EXITED — attach to resurrect», `zellij attach <имя>` или
  session-manager их поднимает. Сам после загрузки ничего не делает.
- **вывод.** Самый близкий к нам UX: панель на месте, команда предложена
  одной клавишей, отказ — оболочка там же.

### WezTerm (resurrect.wezterm)

- **факт.** Плагин сохраняет окна/вкладки/панели в JSON: cwd, имя процесса,
  текст, размеры, активность/zoom; периодически (15 мин по умолчанию);
  шифрование `age`/`rage`/gpg по желанию — без него вывод лежит открытым
  текстом. Процессы не перезапускает — восстанавливает текст. Текст
  удалённых доменов не сохраняется. Проект в архиве, не поддерживается.
  <https://github.com/MLFlexer/resurrect.wezterm>
- **вывод.** У самого WezTerm есть mux-сервер (процессы живут при закрытом
  GUI), но через перезагрузку — только плагины.

### iTerm2

- **факт.** Задачи живут в долгоживущих серверах, а не в детях iTerm2 —
  переживают падение и обновление iTerm2. Cmd-Q по умолчанию их убивает
  (выключается в Advanced). «If you reboot, your jobs will terminate and
  not be restored» — но содержимое окна со scrollback возвращает macOS
  window restoration; тогда сессия получает плашку в обратном видео
  **«Session Restored»**. Нужны два условия: в macOS выключено «Close
  windows when quitting an application», в iTerm2 — «Use system window
  restoration settings».
  <https://iterm2.com/restoration.html>, <https://iterm2.com/why_no_content.html>
- **факт.** Бывают сбои восстановления после перезагрузки:
  <https://gitlab.com/gnachman/iterm2/issues/7571>.

### macOS Terminal.app («Resume»)

- **факт.** После перезапуска приложения/перезагрузки возвращает окна,
  вкладки и содержимое; оболочке выдаётся тот же `TERM_SESSION_ID`, и
  `/etc/bashrc_Apple_Terminal` хранит историю bash отдельно на каждую
  восстановленную сессию (отключение — `~/.bash_sessions_disable`).
  <https://gist.github.com/floam/f535842a16226e77d014d67bade2b2f3>,
  <https://forum.atuin.sh/t/resurrectable-sessions-possible-setting-atuin-session-term-session-id/1331>
- **вывод (память).** С Catalina есть то же для zsh
  (`/etc/zshrc_Apple_Terminal`, `~/.zsh_sessions`) — источник из
  поиска утверждает обратное, не проверено. Процессы не возвращаются:
  новая оболочка в том же cwd с прежним текстом выше.
- **вывод.** Ключевой приём: стабильный id сессии, который переживает
  перезапуск и передаётся новой оболочке через окружение, — оболочка сама
  подхватывает своё состояние.

### Windows Terminal

- **факт.** `firstWindowPreference: "persistedWindowLayout"` (по умолчанию
  `defaultProfile`): сохраняет позицию, размер, имя окна, раскладку вкладок
  и профиль каждой панели, cwd (если оболочка его сообщает); сохраняет
  автоматически («to assist with restoration from crashes»), при `quit` и
  при закрытии последнего окна.
  <https://learn.microsoft.com/en-us/windows/terminal/customize-settings/startup>
- **факт.** С 1.21 (май 2024) — Buffer Restore: текст экрана тоже
  возвращается, снимки лежат текстом в LocalState.
  <https://devblogs.microsoft.com/commandline/?p=9872>
- **факт (issues).** После Windows Update буфер оказывался от последнего
  ручного выхода, а не от перезагрузки — терминал не обрабатывал сообщение
  о конце сеанса (#17179, #17014); cwd восстанавливался только у первой
  панели вкладки (#17283); файлы буфера копились даже без настройки
  (#17206). <https://github.com/microsoft/terminal/issues/17179>,
  <https://github.com/microsoft/terminal/issues/17014>,
  <https://github.com/microsoft/terminal/issues/17283>
- **вывод.** Урок: писать состояние постоянно, а не в обработчике
  завершения — при выключении машины времени на это нет (то же
  предупреждение у VS Code).

### Warp

- **факт.** По умолчанию возвращает окна, вкладки, панели и последние
  блоки; всё в SQLite (`~/.local/state/warp-terminal/warp.sqlite` на
  Linux), перезаписывается при каждом выходе. Отключение не стирает базу.
  <https://docs.warp.dev/terminal/sessions/session-restoration>
- **факт (issue).** «All open tabs lost their working path after system
  reboot» (#3910). Про перезапуск процессов и агентов страница молчит.

### Superset / paradev (Electron, ближайший аналог molf)

- **факт.** Терминалы — в отдельном демоне (Electron как Node,
  `ELECTRON_RUN_AS_NODE=1`), приложение — клиент; переживает перезапуск
  приложения. Если демон умер (перезагрузка, падение, `kill -9`):
  нечистое завершение узнаётся по отсутствию `endedAt` в метаданных на
  диске, и предлагается **cold restore** — человек видит вывод до сбоя и
  новую оболочку в той же папке; «The old process is gone». Уроки из
  статьи: «The default should be persistence, not cleanup»; при открытии
  множества панель — семафор с приоритетом, активная панель первой,
  остальные «hydrate gradually».
  <https://paradev.com/blog/terminal-daemon-deep-dive> (бывший
  superset.sh/blog/terminal-daemon-deep-dive)
- **вывод.** Шторм запусков после перезагрузки (десяток `claude --resume`
  одновременно) — реальная проблема и для нас.

### CRIU (снимок дерева процессов)

- **факт.** Процесс с pty дампится только с `--shell-job` (иначе «dangling
  tty»), поддерживаются только Unix98 pty; с 2023 непривилегированный
  дамп tty возможен с `CAP_CHECKPOINT_RESTORE`.
  <https://criu.org/Special:MobileDiff/979>,
  <https://lkml.iu.edu/hypermail/linux/kernel/2312.1/00626.html>
- **факт.** Не дампится: открытые символьные/блочные устройства, процессы
  под отладчиком, задачи на лениво отмонтированных ФС, GUI на настоящем
  X-сервере; внешние соединения — только со специальными опциями.
  <https://criu.org/What_cannot_be_checkpointed>
- **вывод.** Для «pty + node-агент» после перезагрузки бесполезен:
  (1) только Linux; (2) нужны root или capability, совпадение PID (pid
  namespace) и той же ядерной версии/набора файлов; (3) TLS-соединения
  агента с API на той стороне давно закрыты — при восстановлении агент
  всё равно переподключается, а в каком состоянии окажется его логика
  посреди стрима — непредсказуемо; (4) мастер pty держит наш демон, то
  есть дампить пришлось бы вместе со сторожем. Агенты уже умеют
  продолжать сами по журналу — CRIU решает задачу, которой у нас нет.

---

## В. Агенты продолжают сами

| Агент | Продолжить | Где сессии | Как обёртке узнать id |
|---|---|---|---|
| Claude Code | `claude --resume <id\|имя\|путь.jsonl>`, `-c` — последняя в cwd | `~/.claude/projects/<cwd с - вместо не-букв>/<id>.jsonl`, 30 дней (`cleanupPeriodDays`) | хук `SessionStart`: `session_id`, `transcript_path`, `cwd`, `source`; или заранее `--session-id <uuid>` |
| Codex CLI | `codex resume <id\|имя>`, `--last` (в cwd), `--all` | rollout JSONL в `~/.codex/sessions/ГГГГ/ММ/ДД/` | хуки (`~/.codex/hooks.json`, `codex_hooks = true`): `SessionStart` с `session_id`, `source` (с 0.120 отличает `/clear`) |
| Gemini CLI | `gemini --resume [<idx\|uuid>]`, `--list-sessions` | `~/.gemini/tmp/<hash проекта>/chats/`, 30 дней | в документации не сказано |
| OpenCode | `opencode --session <ses_…>`, `-c` | каталог данных opencode | плагин/хук (так делают herdr и cmux) |
| Copilot CLI | `copilot --resume <id>`, `--continue` | локально (+ синхронизация с GitHub) | herdr-интеграция v2 |
| Cursor CLI | `cursor-agent --resume <chatId>`, `--continue`; `create-chat` выдаёт id заранее | `~/.cursor/chats/` (формат не документирован) | заранее через `create-chat` |
| aider | `--restore-chat-history` (вывод: загружает `.aider.chat.history.md` в начало чата) | файл в корне проекта | id нет — продолжение по каталогу |

Источники по строкам:

- **Claude Code — факт.** <https://code.claude.com/docs/en/sessions.md>:
  что восстанавливает resume — историю, модель, агента, режим разрешений
  (кроме `bypassPermissions` — его надо включить заново флагом), активную
  цель; **прерванный вызов инструмента не перезапускается**; фоновые
  bash/субагенты, умершие с процессом, видны как пометка «не закончилось»,
  и сам ход Claude по ним не начинает. Не восстанавливаются флаги
  `--mcp-config`, `--settings`, `--plugin-dir`, `--add-dir` — их нужно
  передать снова. `--resume <id>` ищет сначала в текущем проекте и его
  worktree, потом во всех проектах. Два терминала на одну сессию без
  `--fork-session` пишут в один журнал вперемешку. Долгий перерыв может
  показать диалог «Resume this conversation?» (стоимость перезаписи
  кэша).
- **Claude Code — факт.** <https://code.claude.com/docs/en/cli-reference>:
  `--session-id` «must be a valid UUID»; `--fork-session` — «create a new
  session ID instead of reusing the original», то есть обычный resume id
  **сохраняет**. `--name/-n` — имя, по которому тоже можно `--resume`.
- **Claude Code — факт.** <https://code.claude.com/docs/en/hooks>:
  общие поля каждого хука — `session_id`, `transcript_path`, `cwd`,
  `permission_mode`, `hook_event_name`; `SessionStart.source` ∈ `startup`,
  `resume`, `clear`, `compact`, `fork`; при `resume`/`fork` ещё
  `seconds_since_last_response`, `context_tokens`. `SessionEnd.reason` ∈
  `clear`, `resume`, `logout`, `prompt_input_exit`, `other`.
  `CLAUDE_ENV_FILE` доступен `SessionStart`.
- **Claude Code — вывод.** `/clear` и `/branch` дают **новый** id в том же
  процессе — следить нужно за каждым `SessionStart`, а не только за
  `startup`. `--session-id` полезен, только когда агента запускает сама
  обёртка; если человек набрал `claude` в оболочке — только хук.
- **Codex — факт.** <https://learn.chatgpt.com/docs/developer-commands?surface=cli>:
  `resume` берёт UUID или имя; если cwd отличается от сохранённого, Codex
  **спрашивает**, какой взять (`tui.resume_cwd = "current"|"session"`
  убирает вопрос, `-C` важнее). `codex exec --ephemeral` не пишет rollout.
  Хуки и путь сессий — по сторонним разборам:
  <https://codex.danielvaughan.com/2026/04/13/codex-cli-session-management-resume-fork-transcripts>,
  <https://dev.classmethod.jp/articles/codex-cli-session-start-hook-clear-distinction/>.
- **Gemini — факт.** <https://geminicli.com/docs/cli/session-management/>;
  автосохранение по умолчанию с v0.20:
  <https://developers.googleblog.com/pick-up-exactly-where-you-left-off-with-session-management-in-gemini-cli/>
- **OpenCode — факт.** `-s <id>` может открыться в каталоге запуска, а не
  сессии: <https://github.com/anomalyco/opencode/issues/28581>.
- **Copilot — факт.** <https://docs.github.com/en/copilot/how-tos/copilot-cli/chronicle>;
  баги: на Windows `--resume=<id>` сразу выходил
  (<https://github.com/github/copilot-cli/issues/3458>), resume терял
  модель (<https://github.com/github/copilot-cli/issues/4397>).
- **Cursor — факт.** <https://cursor.com/docs/cli/reference/parameters>;
  `ls` нельзя вызвать без интерфейса:
  <https://forum.cursor.com/t/cli-headless-doesnt-work-with-ls-no-way-to-get-a-list-of-chat-ids/151821>.

### Агентные мультиплексоры и рабочие места

**herdr** (`references/herdr`, документация 0.8.2,
`docs/versions/0.8.2/website/src/content/docs/session-state.mdx`) — самый
полный и самый близкий образец. **факт:**

| Случай | Процессы живы | Раскладка | Экран | Разговор агента |
|---|---|---|---|---|
| Отсоединение | да | да | да, живой | да |
| Перезапуск сервера | нет | да | только с `pane_history` | только native restore |
| Обновление с `--handoff` | best effort | да | да | да |

- Snapshot restore: рабочие пространства, вкладки, панели, cwd, раскладка,
  фокус; остальное — новая оболочка в сохранённой папке.
- Экран (`[experimental] pane_history = true`, файл `session-history.json`)
  **выключен по умолчанию**: «pane output can include secrets, tokens,
  prompts».
- Native agent session restore **включён по умолчанию**
  (`[session] resume_agents_on_restore = false` выключает). Id сообщает
  только официальная интеграция: для Claude Code — хук, который
  `herdr integration install claude` пишет в `~/.claude/hooks/` и
  `settings.json`, «reports Claude Code session identity to the local
  Herdr socket on session start». 17 агентов, у каждого своя команда
  (`claude --resume <id>`, `codex resume <id>`, `opencode --session <id>`,
  `copilot --resume=<id>` …) и минимальная версия интеграции.
- Агенты продолжаются **после того, как клиент подключился и сообщил размер
  и тему**, по всем вкладкам сразу, не дожидаясь фокуса.
- «Unsupported, missing, invalid, duplicated, or stale session references
  restore as normal shells in the saved pane directory». Если агент
  продолжился — экран из истории для этой панели не подставляется.
- Live handoff — отдельный путь для обновления: старый сервер передаёт
  живые pty новому (у нас это делают сторожа).

**cmux** (macOS). **факт:** <https://cmux.com/docs/session-restore.md>,
<https://cmux.com/blog/session-restore>

- Сохраняет раскладку, cwd, scrollback (best effort, ограниченный текст),
  историю встроенного браузера — в
  `~/Library/Application Support/cmux/session-<bundle-id>.json` плюс кэш
  предыдущего запуска (меню History → Restore Previous App Launch, `⌘⇧O`,
  `cmux restore-session`).
- «cmux does not checkpoint arbitrary live process state» — оболочки, tmux,
  vim возвращаются обычными терминалами.
- Агенты: `cmux hooks setup [<агент>]` ставит хуки; они пишут
  `~/.cmuxterm/<agent>-hook-sessions.json` — id сессии, рабочее
  пространство, поверхность, cwd, pid, очищенная команда запуска. **Из
  окружения выбрасываются токены, пароли, ключи API.**
- Автоматически (настройка `autoResumeAgentSessions`, по умолчанию вкл.)
  запускаются только «trusted» привязки: штатные команды известных агентов
  и префиксы, которые человек одобрил (одобрение привязано к cwd и точным
  значениям окружения). Свои привязки через CLI/сокет сохраняются, но
  ждут ручного восстановления. Обоснование: «avoids replaying stale
  prompts or secrets».

**Claude Squad.** **факт:** tmux-сессия + git worktree на агента;
`c` коммитит и ставит на паузу, `r` продолжает.
<https://github.com/smtg-ai/claude-squad>. Про перезагрузку README молчит.
**вывод:** после перезагрузки tmux мёртв, worktree на диске; агент — только
вручную `claude --continue` в worktree.

**Crystal** — **факт:** заменён Nimbalyst в феврале 2026,
<https://github.com/stravu/crystal>. **Conductor** (Melty Labs, Mac) —
worktree на рабочее пространство, чат-интерфейс, чекпоинты;
<https://thenewstack.io/a-hands-on-review-of-conductor-an-ai-parallel-runner-app/>.
**vibe-kanban** — продолжение по `session_id`, путь worktree сохраняется
«to maintain Claude Code session continuity».
**вывод для всех трёх:** это не терминалы, а чат поверх SDK/`-p`; разговор
хранится как id агента в их базе, и продолжение после перезапуска для них
естественно — каждый ход и так `--resume`. Они не переносимы на наш случай
(интерактивный TUI агента в pty).

**Warp agents** — документация восстановления про агентов молчит; не
нашёл.

---

## Что из этого следует для molf (вывод)

1. **Выход из системы на Linux — путь А**, и он уже назван в
   [plan/server-service.md](../../docs/plan/server-service.md): linger
   (сторожа в `app.slice` переживут), плюс отдельный scope на случай
   `KillUserProcesses=yes`. На macOS и Windows — только путь Б, и
   перезагрузка везде — путь Б.
2. **Писать на диск сразу по событию**, не в обработчике выключения
   (VS Code, Windows Terminal обожглись). Нечистое завершение узнавать по
   отсутствию отметки «закрыто штатно» (paradev `endedAt`).
3. **Id агента — от хука, не из argv.** Все, кто довёл это до работы
   (herdr, cmux), ставят агенту хук, который сообщает id в сокет. Для
   Claude Code: `SessionStart` даёт `session_id` и `cwd`, и на каждом
   `/clear` id новый. Наш плагин Claude Code
   ([research/claude-plugin](../claude-plugin/)) — естественное место.
4. **Автоматически — только знакомое.** Zellij: команда ждёт Enter, ESC —
   оболочка. cmux и herdr: автоматически только штатный resume известного
   агента, остальное — оболочка в cwd. tmux-resurrect: белый список.
   Произвольную команду (`npm run dev`, `rm …`) без согласия не повторяет
   никто.
5. **Экран — по желанию, по умолчанию выключен** (herdr — секреты; WezTerm
   плагин — шифрование). Если агент продолжился, экран не нужен — агент
   перерисует свою историю сам.
6. **Плашка о восстановлении** — у VS Code «History restored», у iTerm2
   «Session Restored»: человек должен видеть, что процесс новый.
7. **Шторм запусков**: десяток агентов после загрузки — очередь, активная
   вкладка первой (paradev); herdr ждёт размер окна, прежде чем запускать.
8. **Что ломается у агентов при resume**: Claude теряет
   `bypassPermissions`, `--mcp-config`, `--add-dir`, прерванный вызов
   инструмента не повторяет; Codex спрашивает про cwd; OpenCode может
   открыться не в той папке; Copilot терял модель. Значит, запускать
   resume нужно в сохранённом cwd и с сохранёнными флагами запуска —
   а не голым `--resume <id>`.
9. **CRIU — нет**: только Linux, права, PID, а агенты и так продолжают по
   журналу.
