# Claude Code: чат поверх живого TUI через плагин

**Вопрос.** Можно ли показать сессию Claude Code в окне molf как чат, не
отнимая у агента терминал: агент работает в PTY как обычно, а molf получает
поток событий, отвечает на разрешения и шлёт сообщения — без разбора экрана
и без нажатий клавиш за человека. Кандидат — плагин с function hooks на
TypeScript, который Claude Code грузит в свой процесс (`--plugin-dir`).

**Вывод (2026-10-05, Claude Code 2.1.288).** Можно, всё нужное есть и
работает в интерактивном TUI:

- **Загрузка.** `claude --plugin-dir <папка>` грузит модуль на один запуск,
  файлов пользователя не трогает; `claude plugin validate` проверяет модуль
  до запуска. Валидатор строг: `$` передаётся только функциям верхнего уровня
  файла, имена переменных окружения — литералами.
- **Связь с демоном.** `$.http.fetch(url, { socketPath })` ходит по
  unix-сокету. Путь сокета ограничен ~100 байтами (`AF_UNIX`): из длинного
  scratchpad-каталога запрос падал, из `/run/user/<uid>` работает.
- **Поток ответа.** `turn.step` — генератор кусков: `thinking`, `text`
  (по несколько символов), `tool` (имя и id), `input` (JSON аргументов
  кусками), `stop` (`stopReason`, `usage`).
- **Разговор.** `session.append` отдаёт каждую запись с `door`: `prompt`,
  `response`, `tool-result`, `attachment` (служебные system-reminder — их в
  чат не пускать), `notice`. Ответ модели приходит записями по блоку.
- **Разрешения.** `tool.check`: `next(e)` даёт решение движка; на `ask`
  плагин ждёт демон и возвращает `allow` или `deny` — инструмент выполнился,
  диалога в TUI не было. Ожидание `$`-вызова не тратит бюджет хука.
  Решения «на всю сессию» у `tool.check` нет — только `allow`/`deny`/`ask`.
- **Ввод.** Входящего канала у плагина нет; длинный опрос
  (`$.clock.every` + `fetch`, демон держит ответ до 25 с) работает.
  `$.prompt.submit({ text, asUser: true })` начинает ход, как будто человек
  нажал Enter; TUI показывает строку «Prompt from the … plugin».
- **Конец хода.** `turn.complete` с `reason: "answer"`.
- **Режим и команды.** Прямой смены режима разрешений нет; есть `/plan` и
  строка `permissionMode` в `$.config` — но это настройка пользователя по
  умолчанию, запись правит его файл. `$.command.run` выполняет `/model`,
  `/effort`.

Чего не проверяли: сабагенты (`agentId`), `AskUserQuestion`, компакция,
поведение при долгом (минуты) ожидании ответа на разрешение.

Сессия Claude, запущенная из другой сессии Claude, наследует
`CLAUDE_CODE_CHILD_SESSION` и не сохраняет транскрипт; прогоны шли с
вычищенными `CLAUDE*`.

## Файлы

| файл | что |
|---|---|
| `plugin/` | плагин-зонд: шлёт `start`, `append`, `chunk`, `ask`, `complete` в сокет, опрашивает `poll` |
| `probe_server.py` | HTTP-сервер на unix-сокете: пишет всё в лог, на `/ask` отвечает `ANSWER`, на `/poll` один раз отдаёт `PUSH` через `PUSH_AFTER` секунд |
| `run_tui.py` | настоящий `claude` в pty, по желанию печатает `PROMPT` |

```sh
K=/run/user/$UID/molf-probe.sock
ANSWER=allow PUSH="Reply with the single word pong." PUSH_AFTER=8 \
  python3 research/claude-plugin/probe_server.py $K probe.log &
env -u CLAUDE_CODE_CHILD_SESSION MOLF_PROBE_SOCKET=$K \
  PROMPT="Use the Bash tool to run exactly: touch /tmp/molf-probe-x" \
  python3 research/claude-plugin/run_tui.py \
  "claude --model haiku --permission-mode default --plugin-dir $PWD/research/claude-plugin/plugin" 45 screen.bin
```
