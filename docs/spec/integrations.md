# Интеграции: сервисы хоста для человека и его агентов

Интеграция — внешний сервис, к которому подключён **хост**: токен лежит у
демона того хоста, где работают агенты, и демон сам ходит в сервис. Человек
пользуется сервисом из окна (опубликовать выделение, ответ агента, дифф,
буфер обмена), агенты этого хоста — через MCP-сервер flof, который шим
добавляет к их запуску. Первая интеграция — **paste.dev.su**, сервис
сниппетов знакомого владельца: текст в публичную страницу со ссылкой.
Добавлено 2026-10-19 по просьбе владельца («как в Claude-аппе подключать
интеграции»); решения — D400–D405. Вторая — **OpenRouter** (2026-10-27,
D459): ключ хоста, на котором Claude Code запускается на чужих моделях —
DeepSeek из меню «+» (IN16–IN19). Инструментом для агентов он не
является.

## Что это для хоста

**IN1. Хосту — список интеграций, клиенту — только состояние** (D400).
Демон знает перечень интеграций своей сборки (`pastedev`, `openrouter` —
в таком порядке их и показывает страница) и о каждой говорит `IntegrationInfo { id, connected, account?, base_url?,
unverified, problem? }`: подключена ли, чья (имя, которое назвал сервис),
куда, подтвердил ли сервис токен и что пошло не так в последний раз. Токен
не уходит ни одному клиенту ни в одном сообщении — ни окну, ни телефону, ни
`ctl`. Состояние — в снимке `DaemonState.integrations` и в
`StateChanged.integrations` целиком при каждом изменении (PR2, D259).

**IN2. Вызовы** (D400). `ListIntegrations` → `Integrations { list }`;
`ConnectIntegration { id, token, base_url? }` → `Integrations` — демон
сначала спрашивает сервис, чей это токен, и только потом его хранит:
отказ сервиса или недоступный сервис не сохраняют ничего;
`DisconnectIntegration { id }` → `Integrations` — файл токена удалён;
`PublishPaste { source, name?, kind? }` → `Published { url }`. `source` —
`Text { content }` или `Diff { session, path? }`: дифф одного файла или
всех изменений репозитория папки сессии, его читает демон на хосте сессии
(как панель изменений, D300) — мегабайт диффа не ездит к окну и обратно.
Токен в протоколе — `Secret`: в JSON и MessagePack это строка, а в `{:?}` —
`Secret(…)`, так что вызов, попавший в журнал, токена не покажет.

**IN3. Отказы — кодом** (L5). `ErrorDetails.integration` —
`IntegrationFailure`: `unknown_integration`, `not_connected`, `bad_token`
(пустой, с пробелами, переводами строк, управляющими символами),
`bad_base_url`, `empty`, `too_large { limit }` (ничего не отправлено),
`refused { status, code?, message? }` (статус и конверт ошибки сервиса),
`unreachable { detail }`, `unreadable { detail }`. Слова — у клиента:
окно и `molf-server` пишут их из своих каталогов; 401 — «paste.dev.su did
not accept the token. Connect again with a new one.» Сам отказ не говорит,
чей он: фразу с именем сервиса выбирает тот, кто знает, о какой
интеграции был вызов (карточка, лист, `ctl` по своему `ID`, запуск
DeepSeek — OpenRouter; публикация — paste.dev.su), и каждая такая фраза
написана целиком для своего сервиса (D459).

**IN4. Телефон публикует, но не подключает** (MB5, D400). В белом списке
телефона — `ListIntegrations` и `PublishPaste`: спаренный телефон и так
печатает в любую оболочку хоста, публикация ничего к этому не добавляет.
`ConnectIntegration`, `DisconnectIntegration` и `SpawnOpenRouter` (IN17) —
`refused` `local_only`: подключение — настройка хоста, как правка
`daemon.json`, токен набирается за столом, и пользуется ключом
OpenRouter тоже стол. Окно с другой машины (`proxy` по `ssh`) —
локальный клиент демона: окно на Mac подключает opolelink.

## Где лежит токен

**IN5. В каталоге состояния, у демона, `0600`** (D401).
`<state>/integrations/<id>.json` — `{ token, base_url, account, verified,
stored_at }`; файл создаётся сразу с правами `0600` и переименованием на
место, каталог — `0700`. Файл с битами группы или всех при чтении
сужается до `0600`, в журнале строка. Не каталог конфигурации: его
человек часто держит в репозитории dotfiles или пишет менеджером
конфигурации — токену там не место. Не `daemon.json`: его значения
целиком уходят окну настроек (`SubscribeDaemonSettings`). Рядом с другим
секретом демона — ключом сети в `net/`.

**IN6. Токен не попадает в слова** (D401). Тип токена в демоне печатает
`Token(…)`; каждая строка, которая могла вернуться с ним, — слова сервиса,
ошибка транспорта `ureq`, имя аккаунта — проходит `redact` (токен
вырезан) и обрезается до 500 символов, прежде чем попасть в
`CallError`, `IntegrationInfo.problem` или журнал. Токен — только видимый
ASCII без пробелов (нечем разорвать заголовок); префикс сервиса
`pds_live_` не требуется — это дело сервиса. Адрес — только `https://`,
или `http://` к `127.0.0.1`, `localhost`, `::1`: токен не идёт по сети
открытым текстом; без пользователя, запроса и фрагмента.

## paste.dev.su

**IN7. HTTP API, а не CLI** (D402). Читано по исходникам сервиса
(`volandevovan/pastedev`, ветка `main`, 2026-10): `pastedev-cli publish` и
его MCP-сервер ходят не в `POST /paste` из примера с `curl` (тело как есть,
имени нет), а в `POST /api/v1/snippets` с JSON `{ type, name, body }` —
ответ `201` со сниппетом, в нём `url`. Токен проверяется `GET
/api/v1/auth/me` (так делает `pastedev-cli auth`): `200` с пользователем —
`account` из `username`; `401` — ключ не знают, `403` — аккаунт не одобрен
или у ключа нет права: подключение отказано. `404`/`405` — инстанс без
этой ручки: токен хранится с `unverified`, первая публикация — первое
слово о нём. Заголовок — `Authorization: Bearer`. Тело больше 1 МиБ
(`MAX_SNIPPET_BYTES` сервиса) не отправляется; имя длиннее 255 байт
обрезается по границе символа; `url` ответа принимается, только если это
`http(s)://` без пробелов. Сроки — 15 с на проверку, 30 с на публикацию.
Адрес по умолчанию — `https://paste.dev.su`; у CLI умолчания нет.

**IN8. Тип по расширению, как у CLI.** `.md`/`.markdown` — `markdown`,
`.html`/`.htm` — `html`, остальное — `code`; явный `kind` важнее. Ответ
агента из чата публикуется как Markdown, дифф — `code` с именем
`<путь>.diff` или `changes.diff`. Страница публичная, без срока
(`visibility` и `lifetime_seconds` сервиса не задаются).

**IN9. 401 при публикации — проблема на карточке** (D400). Отказ сервиса
`401`/`403` на публикации ставит `problem` интеграции и рассылается всем
подписчикам: страница Integrations говорит «не принял токен», пока
человек не подключит заново; следующая удачная публикация тем же или
новым токеном проблему снимает. Слишком большой текст или недоступный
сервис о токене ничего не говорят и проблему не трогают.

## Агенты: `molf-server mcp`

**IN10. MCP-сервер flof** (D403). `molf-server mcp --runtime-dir DIR` —
MCP по stdio: JSON-RPC 2.0, по сообщению на строку, в stdout ничего
другого (журнал — в stderr). Версии — `2025-11-25`, `2025-06-18`,
`2025-03-26`, `2024-11-05` (их знает Claude Code 2.1.274, прочитано из его
бандла): эхо версии клиента, если она из этих, иначе новейшая.
`initialize` (возможности `tools { listChanged: false }`, `serverInfo` —
`flof` и сборка, `instructions`), `ping`, `tools/list`, `tools/call`;
уведомления (`notifications/initialized`, `notifications/cancelled`) и
ответы клиента — без ответа. Неизвестный метод — `-32601`, неизвестный
инструмент — `-32602`, не JSON — `-32700` с `id: null`, массив —
`-32600`. `tools/call` — на своём потоке: `ping` во время публикации не
ждёт её.

**IN11. Инструменты подключённых интеграций.** На каждый `tools/list`
сервер спрашивает демон (`ListIntegrations`, соединение наблюдателя,
CT4): пока paste.dev.su не подключён — список пуст, после — сразу, без
перезапуска агента. Подключённый OpenRouter инструментов не даёт. `paste_publish { content, name?, kind? }` и
`paste_publish_file { path, name?, kind? }` — файл читает сам сервер в
папке, где агент его запустил (как `pastedev-cli publish report.md`): отчёт
не гоняется через модель. Результат — текст с адресом и, с `2025-06-18`,
`structuredContent { url }` по `outputSchema`; аннотации — не только
чтение, не разрушает, открытый мир. Ошибка аргументов, файла или
сервиса — результат с `isError` и фразой из каталога `molf-server`.
Публикует демон: токен в процесс агента не попадает.

**IN12. Шим добавляет сервер, пока есть файл** (D404). Демон держит
`<runtime>/mcp.json` ровно пока подключено то, у чего есть инструменты, —
paste.dev.su; один OpenRouter файла не создаёт, иначе каждый агент
получал бы пустой сервер `flof` (D459), — и `integrations.agents`
(по умолчанию `true`) в `daemon.json` включён; пересчитывает при
подключении, отключении, перечтении `daemon.json` и старте. Файл —
конфигурация Claude Code с одним stdio-сервером `flof`: команда —
ссылка `<runtime>/molf-server` на бинарник демона (её кладёт `install`
рядом с `molf-hook`, чтобы обновление не переписывало шим под агентом),
аргументы `mcp --runtime-dir <runtime>`. Шим, внутри терминала molf и
при читаемом файле, ставит слова перед словами человека (`set --`, так что
и запуск без хуков их получает): Claude Code — одно слово
`--mcp-config=<файл>` (через `=`: опция берёт сколько угодно значений, и
промпт после неё с пробелом стал бы ещё одним файлом; сверено в commander
внутри Claude Code 2.1.274), Codex — `-c mcp_servers.flof.command=…`,
`-c mcp_servers.flof.args=[…]`, `-c
mcp_servers.flof.default_tools_approval_mode="prompt"` (ключи есть в
0.155 и 0.163; Codex чистит окружение сервера, поэтому каталог — в
аргументах). Свои MCP-серверы человека остаются: `--mcp-config`
добавляется к ним; `--strict-mcp-config` человека — шим не добавляет
ничего. Переезд Claude Code на другой аккаунт (D295) наше слово
`--mcp-config` не переносит — шим добавит его снова. На Windows шим
файла не читает — сервера нет; с `agents.track: false` шимов нет — тоже.

## Окно

**IN13. Settings → Integrations** (C13, D405, D459). Страница хоста между
Agents и Dictation. Карточка на сервис — paste.dev.su (плитка «P») и под
ней OpenRouter (плитка «O»): имя, что он делает, строка состояния — «Connected as …», «Connected; the service
could not confirm the token yet», «Not connected» — и проблема цветом
внимания (IN9), не стандартный адрес — моноширинно. Connect открывает
лист: поле токена со скрытым вводом, «Address» (пусто —
`https://paste.dev.su`), Connect с ожиданием («Checking the token with
paste.dev.su…») и отказом словами; удача закрывает лист. Disconnect
спрашивает «Disconnect paste.dev.su on …?». У OpenRouter в листе — «Key»
(`sk-or-v1-…`, «Make one on openrouter.ai under Keys»), адрес по
умолчанию `https://openrouter.ai/api`, «Checking the key with
OpenRouter…», «Disconnect OpenRouter on …?»; селекторы отладки —
`integration-connect-<id>`, `integration-status-<id>`,
`integration-disconnect-<id>`. Ниже — переключатель «Give
agents these services» (`integrations.agents`; инструмент — только у
paste.dev.su) и примечание: токены хранит демон хоста и в окно не
возвращает, страницы публичные. Последний раздел — «DeepSeek on
OpenRouter» (IN19). Без
связи с демоном страница говорит то же, что остальные страницы хоста.
Токен живёт в окне, пока открыт лист, — в маскированном поле — и больше
нигде: ни в `settings.json`, ни в `windows.json`.

**IN14. Публикация из окна** (D405). Четыре входа, все — через демон
хоста, где сессия:

- меню терминала по правой кнопке — Copy, Paste и «Publish to
  paste.dev.su» (выделение читается тем же путём, что копирование, T6);
  меню нет, пока мышью владеет программа (T5), — правая кнопка её; с
  Shift меню открывается и там, как Shift и с левой кнопкой;
- «…» у сообщения чата и правая кнопка на нём (D443) — Copy и «Publish
  to paste.dev.su»;
- «Share diff» в шапке панели изменений — «This file» (открытый) и «All
  changes» (`PasteSource::Diff`); дифф, который пришлось бы обрезать, не
  публикуется (`too_large`);
- палитра — «Publish clipboard to paste.dev.su» (`integrations::PublishClipboard`)
  через хост вкладки впереди.

Пока на хосте ничего не подключено, ни одного из них нет: пункта меню,
кнопки, строки палитры (`Need::Paste` прячет, а не гасит). Итог один:
адрес — в буфер обмена, тост «Published. The link is on the clipboard.» с
адресом и кнопкой Open (только `http(s)`); отказ — тост словами IN3.

## `ctl`

**IN15. `molf-server ctl integrations`** (CT1, D400). `integrations
[list]` — строка на интеграцию через табуляцию (id, `connected` или `-`,
аккаунт, адрес); `integrations connect ID --token-file FILE|-
[--base-url URL]` — токен из файла или stdin (первая строка), никогда из
аргумента: `ps` и история оболочки его бы сохранили; `integrations
disconnect ID`; `integrations publish [FILE|-] [--name N] [--kind K]` —
адрес в stdout. `--json` — объект, как у остальных команд (CT2); отказ
интеграции — код `integration`, выход 2, фраза — словами сервиса `ID`
(«OpenRouter did not accept the key…»; D459). `ID` — `pastedev` или
`openrouter`.

## OpenRouter: Claude Code на чужих моделях

**IN16. Ключ — вторая интеграция** (D459). `openrouter` хранится, как
токен paste.dev.su (IN5, IN6): `<state>/integrations/openrouter.json`,
`0600`, `Token(…)` в `{:?}`, `redact` для слов. Адрес по умолчанию —
`https://openrouter.ai/api` (без `/v1`: это и есть `ANTHROPIC_BASE_URL`
для Claude Code). Проверка при подключении — `GET {base}/v1/key` с
`Authorization: Bearer`: `2xx` — подключено, `account` — `data.label`
ключа (имя, данное человеком, или по умолчанию замаскированный кусок
ключа; проходит `redact`); `401`/`403` — отказ; иное — `refused` со
статусом и `error.message`, недоступный — `unreachable`. Сроки — как у
paste.dev.su (15 с). Тесты сервис не спрашивают: проверка падает, если
адрес начинается с `https://openrouter.ai`.

**IN17. `SpawnOpenRouter`** (D459). `{ cwd, model, small_model, flags,
cols, rows, name? }` → `Spawned { session }`; только окно и другие
локальные клиенты (IN4). Демон:

- проверяет `model` и `small_model` — `openrouter_model_ok`:
  `[A-Za-z0-9._:/~-]{1,128}` (то же окно проверяет у себя) — и каждое
  слово `flags` — простое слово без пробелов и метасимволов оболочки;
  иначе `unsupported`;
- берёт ключ и адрес из хранилища; нет ключа — `failed` с
  `integration: not_connected`;
- папка Claude Code — `<state>/openrouter/claude` (`0700`), одна на хост;
  нарочно не `~/.claude-*`: поиск аккаунтов (D295, D377), опрос лимитов,
  «Add account» и список разговоров туда не смотрят, а случайный `/login`
  в ней не сделает её аккаунтом человека;
- кладёт `<папка>/.claude.json` = `{"hasCompletedOnboarding":true}` (`0600`),
  только если файла нет: Claude Code переписывает его, пока работает.
  Ни `skipDangerousModePermissionPrompt`, ни доверия папкам не пишет —
  предупреждение bypass и вопрос о доверии папке человек отвечает сам,
  один раз, в терминале;
- рождает сессию-оболочку (программа — настроенная оболочка) с
  окружением: `MOLF_CLAUDE_ACCOUNT` и `CLAUDE_CONFIG_DIR` = папка,
  `ANTHROPIC_BASE_URL` = адрес из хранилища, `ANTHROPIC_AUTH_TOKEN` =
  ключ, `ANTHROPIC_API_KEY` = пусто (заданная пустой, не снятая),
  `ANTHROPIC_MODEL`, `ANTHROPIC_DEFAULT_FABLE_MODEL`,
  `ANTHROPIC_DEFAULT_OPUS_MODEL`, `ANTHROPIC_DEFAULT_SONNET_MODEL`,
  `CLAUDE_CODE_SUBAGENT_MODEL` = `model`, `ANTHROPIC_DEFAULT_HAIKU_MODEL` =
  `small_model`, `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`. Каждый
  уровень задан: иначе `/model` и субагенты послали бы через OpenRouter
  идентификаторы Claude, и человек платил бы за настоящий Claude;
- набирает у приглашения ` claude <flags> --model <model>` (пробел
  впереди — мимо истории; слова в кавычках по правилам оболочки, как у
  `moves::command_line`: `~deepseek/…` — в кавычках).

Ключ — только в окружении нового процесса. Его нет в набранной строке,
в аргументах, в `sessions.json`, в журнале, в полях `tracing` и в
сообщениях клиентам; `Born` и запуск никогда не печатаются через `{:?}`.
Окружение наследуют все команды этой вкладки, в том числе инструмент
Bash агента: ключ читаем самим агентом — цена способа (D459).

**IN18. Отметка сессии и восстановление** (D459, D296). У сессии —
`Profile::OpenRouter { model, small_model }` (в `Meta`, `Born`,
`KeptSession.profile` — по умолчанию нет, без него не пишется;
`Kept::VERSION` прежний). Перезапуск демона восстанавливает сессию с
отметкой — или ту, чей разговор лежит в папке OpenRouter, — с тем же
окружением, собранным заново из хранилища: модель — из сохранённого
`--model` возобновления, иначе из отметки; малая — из отметки. Нет
ключа (или модели) — сессия возвращается простой оболочкой без
Claude Code и без переменных OpenRouter; журнал говорит об этом без
ключа. Такая сессия не принадлежит аккаунтам человека (S7, S8): её не
переносит ни `SetAccount`, ни `SetProjectAccount`, автоматическое
переключение её не записывает в переезды, очередь не ждёт для неё
аккаунта, и одна она не включает опрос лимитов.

**IN19. Окно: DeepSeek в «+» и модели** (D459). Меню «+» вкладок и
шапки проекта показывает подменю «DeepSeek» между Codex и Terminal,
только если у хоста, где «+» запустит сессию, OpenRouter подключён, и
список `openrouter.models` не пуст (S5b). Пункт — модель без ведущего
`~` и без `deepseek/`. Выбор — `SpawnOpenRouter` с `model`,
`openrouter.small_model` (не идентификатор — тогда сама модель) и
словами `agent.command` после программы, если это Claude Code
(`--dangerously-skip-permissions` по умолчанию), иначе без слов. В
Settings → Integrations, под карточками, — раздел «DeepSeek on
OpenRouter»: список моделей фишками с удалением и полем добавления
(не идентификатор — сказано, не записано), поле малой модели и две
ссылки в браузер — «DeepSeek models on OpenRouter»
(`https://openrouter.ai/deepseek`) и «All models»
(`https://openrouter.ai/models`). Модели — окна (`settings.json`), одни
для всех хостов; ключ — у каждого хоста свой.

## Чего нет

- Видимость и срок жизни страницы (`visibility`, `lifetime_seconds`,
  `burn_after_read` сервиса): всё публикуется публичным и бессрочным.
- Остальные инструменты `pastedev-cli mcp` — список, правка, удаление
  своих сниппетов.
- MCP на Windows (шим `molf-shim` файла не читает).
- Подключение с телефона и страница интеграций на телефоне; DeepSeek в
  телефоне.
- Список моделей с OpenRouter (`/api/v1/models`): модели — то, что
  человек вписал.
- Разговоры сессий OpenRouter в списке разговоров проекта и их
  возобновление оттуда: папка OpenRouter — не `~/.claude-*`, список её
  не видит (D459).
- Ключ OpenRouter вне окружения агента (`apiKeyHelper`): см. D459,
  «Альтернативы».

## Допущения

- OpenRouter говорит протоколом Claude Code по
  `ANTHROPIC_BASE_URL=https://openrouter.ai/api` с ключом в
  `ANTHROPIC_AUTH_TOKEN` и пустым `ANTHROPIC_API_KEY`, а `GET /api/v1/key`
  отвечает `{ "data": { "label", … } }` — по документации OpenRouter; с
  настоящим ключом не проверено (D459).
- `~deepseek/deepseek-pro-latest` и `~deepseek/deepseek-flash-latest`
  OpenRouter принимает как модели, а Claude Code принимает их в
  `--model` без своей проверки — не проверено вживую.
- API paste.dev.su — как в `main` его репозитория на 2026-10-19
  (`crates/core/src/snippet.rs`, `user.rs`, `error.rs`,
  `crates/server/src/snippets/handlers.rs`, `crates/cli/src/client.rs`).
  Настоящий сервис из тестов не спрашивался ни разу.
- Claude Code сливает серверы `--mcp-config` с серверами человека и не
  путает своё `flof` с его `pastedev`: сверено по `claude --help` 2.1.274;
  вживую не запускался (квота владельца).
- Codex принимает `mcp_servers.<имя>.*` через `-c` и `prompt` в
  `default_tools_approval_mode` — по исходникам `rust-v0.155.0` и
  `rust-v0.163.0`; бинарника codex на Mac нет, вживую не проверено.

## Приёмка

1. Settings → хост → Integrations: «Not connected», Connect; токен в
   листе, Connect — «Connected as <имя>»; на хосте
   `<state>/integrations/pastedev.json` с `-rw-------`, в
   `daemon.json` и файлах окна токена нет.
2. Неверный токен — отказ словами в листе, файла нет.
3. Новый `claude` в терминале хоста: `/mcp` показывает `flof` с
   `paste_publish`; просьба «опубликуй этот отчёт ссылкой» — Claude
   спрашивает разрешения, ссылка открывается.
4. Выделение в терминале → правая кнопка → Publish: ссылка в буфере,
   тост с Open; в vim с мышью правая кнопка — у vim.
5. «…» у ответа агента → Publish — страница Markdown.
6. Панель изменений → Share diff → All changes — дифф с новыми файлами.
7. Палитра → «Publish clipboard to paste.dev.su».
8. Disconnect: вопрос, затем «Not connected»; у нового `claude` сервера
   `flof` нет; ни одного входа публикации в окне.
9. `integrations.agents: false` — у нового агента сервера нет, токен
   остался.
10. Телефон: `ConnectIntegration` — `local_only`, `PublishPaste` —
    публикует.
11. OpenRouter: карточка «O», Connect с ключом — «Connected as <label>»;
    `<state>/integrations/openrouter.json` `-rw-------`; `mcp.json` не
    появился (без paste.dev.su).
12. «+» → DeepSeek → модель: вкладка, в ней набрано `claude
    --dangerously-skip-permissions --model '~deepseek/…'`; Claude Code
    спрашивает про bypass и доверие папке один раз; `/status` — адрес
    OpenRouter; ключа на экране нет.
13. На хосте без ключа OpenRouter DeepSeek в «+» нет.
14. `molf --stop`/обновление: сессия возвращается на OpenRouter; после
    Disconnect — простой оболочкой.

## Проверено

Слой 1 (`cargo test`): `molf-proto/tests/integrations.rs` — все вызовы,
ответы и поля состояния в JSON и MessagePack, `{:?}` вызова и байты
снимка без токена; `molf-server` `integrations::tests` — запрос
публикации и проверки против слушателя на `127.0.0.1` (строка запроса,
`Authorization: Bearer pds_test_x`, JSON-тело), конверт отказа с токеном в
словах сервиса — вырезан, слишком большое и пустое — без соединения,
`https`/loopback, файл `0600` в каталоге `0700` и сужение открытого;
`tests/integrations.rs` — демон в процессе против подменного сервиса
(`tests/common/paste.rs`): подключение и рассылка без токена, отказ без
файла, публикация текста и диффа сессии, 401 — проблема всем, файл MCP
следует подключению и `integrations.agents`, `ctl integrations` с
токеном из stdin; `tests/net.rs` — телефон публикует и не подключает;
`tests/mcp.rs` — `molf-server mcp` бинарником этой сборки:
`initialize` и версии, `ping`, уведомления без ответа, коды JSON-RPC,
пустой список без подключения и инструменты после, публикация текстом и
файлом, ошибки как `isError`, старый клиент без `structuredContent`;
`molf-agents` `shim_tests` — слова шима у Claude Code и Codex, только
пока есть файл, `--strict-mcp-config`, вне molf ничего;
`tests/end_to_end` — шим, подменный `claude`/`codex`, их `--mcp-config`
и `-c` разобраны как CLI их разберёт (JSON, TOML), сервер из них запущен
с очищенным окружением и отвечает на `initialize`.

OpenRouter (D459), слой 1: `integrations::tests` — проверка ключа против
слушателя на `127.0.0.1` (`GET /v1/key` под адресом, `Bearer`, `label`
без ключа, без `label`, 401 с конвертом без ключа, 500, недоступный),
свои адреса по умолчанию и «инструменты — только у paste.dev.su»;
`tests/integrations.rs` — подменный OpenRouter (`tests/common/openrouter.rs`):
неверный ключ не хранится, верный — `0600`, `label` как аккаунт, ключа
нет в ответах, `mcp.json` не появляется, с paste.dev.su — появляется и
уходит с ним, OpenRouter остаётся; `ctl integrations connect openrouter`
говорит словами OpenRouter; `tests/openrouter.rs` — IN17 и IN18 с
подменным `claude` за шимом (окружение, строка, папка, восстановление,
отказы); `tests/net.rs` — телефону `SpawnOpenRouter` — `local_only`;
`molf-proto/tests/integrations.rs` — вызов в обоих кодированиях,
проверка идентификатора модели.

Слой 2, OpenRouter (`gui/tests/plus.rs`): вторая карточка подключает
ключ, и он уходит демону с адресом по умолчанию; DeepSeek в «+» — только
с ключом; модель в подменю — `SpawnOpenRouter` с моделью, малой и
флагами; страница добавляет модель, отказывает не-идентификатору и
меняет малую.

Слой 2 (`#[gpui::test]`, `gui/tests/integrations.rs`): страница — Connect,
набранный токен уходит демону один раз и никуда больше, лист
закрывается, Disconnect спрашивает; пустой токен не отправляется,
другой адрес — без слэша; без подключения палитра и меню терминала
публикации не предлагают и команда ничего не делает; с подключением —
строка палитры, пункт меню, буфер обмена становится адресом, тост с Open;
отказ демона сказан словами; «Share diff» — только с подключением.

Вживую (2026-10-19, release-сборка на Mac отдельным экземпляром со своими
каталогами и подменным сервисом на `127.0.0.1`): `ctl integrations
connect` с токеном из stdin, файл `0600` в каталоге `0700`, `mcp.json`;
шим в терминале окна дал подменному `claude` `--mcp-config=` перед
промптом (приёмка 3 — до настоящего Claude Code); `molf-server mcp`
через ссылку runtime опубликовал текст (IN11). Страница, лист и тост
вживую не снимались — без синтетического ввода до них не дойти; их
держит слой 2. Настоящий токен и настоящий paste.dev.su — у владельца
([план](../plan/README.md#ждут-владельца)).

## Из архива и у других

| что | откуда | чем отличается |
|---|---|---|
| из архива | — | ничего: интеграций в архиве не было |
| Коннекторы Claude-аппа | claude.ai | подключение — у хоста, а не у аккаунта; агенты получают их MCP-сервером flof, а не своим входом |
| `pastedev-cli auth`/`publish`/`mcp` | `volandevovan/pastedev` | токен у демона, а не в `~/.config/pastedev/credentials` каждой машины; инструменты — только публикация |
| Claude Code через OpenRouter | руководство OpenRouter для Claude Code | переменные не в профиле оболочки человека, а в окружении одной вкладки, собранном демоном из ключа хоста; своя папка Claude Code; каждый уровень модели задан |
