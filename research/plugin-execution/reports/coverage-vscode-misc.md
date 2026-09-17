# Покрытие API: пятнадцать «не инструментальных» расширений VS Code

Стресс-тест формы из [`sdk.md`](../sdk.md) и контракта из
[`protocol.md`](../protocol.md): берём популярные расширения VS Code, которые
не про редактор и не про dev-tooling, плюс агентные, и кладём их на наш API
фича за фичей. Цель — найти дыры, а не подтвердить дизайн. Список фич каждого
расширения взят с его страницы в маркетплейсе или из README на GitHub
(2026-09-17); где страница оказалась тонкой, это сказано.

Что читалось как API: `sdk.md` целиком (в том числе «Карта API: по
источнику» и «Уточнения после спайка»), `protocol.md` (в том числе
«Вырезано после ревизии»), `design.md` («Что демон делает за плагина»,
«Интерфейс», «Форма для автора и не-панельные плагины»),
`examples/showcase` и `examples/swarm`. Границы molf, на которые ссылаюсь:
PL10 («ни цвета, ни пикселя»), D40 (нет «активной сессии» как цели), «Что
плагину не даётся» в `docs/spec/plugins.md` (сокеты, WebSocket), F3
(буфер обмена и уведомления — эффекты окна, фаза 2), нет редактора вовсе.

Обозначения дыр — `G-<имя>`; сводная таблица и список в конце.

---

## 1. GitHub Copilot Chat как панель («чат к любому CLI- или HTTP-агенту»)

Источник: маркетплейс `GitHub.copilot-chat` и `code.visualstudio.com/docs/copilot/chat/copilot-chat`.

**Что делает**
- панель чата с потоковым ответом (токены по мере генерации), стоп/«steer»/очередь запросов во время ответа;
- slash-команды (`/`) и `#`-упоминания контекста: файлы, папки, символы, вывод терминала, проблемы;
- вложение изображений (скриншоты, макеты);
- `!` в начале сообщения — выполнить команду терминала прямо из чата;
- несколько сессий чата параллельно, переключение без потери контекста, история, поиск по переписке;
- выбор модели/провайдера (Claude, Codex, …), режимы ask/edit/agent;
- блоки кода в ответе с действиями «вставить в терминал», «копировать», «применить», просмотр diff изменённого файла;
- OS-уведомления о готовом ответе и о запросе подтверждения;
- голосовой режим.

**На нашем API**

- *Агент как процесс.* Долгоживущий CLI-агент (`claude -p --output-format stream-json`, `codex`, `aider --message`) — `cx.process().spawn(cmd(..)).stdin().stdout(Framing::JsonLines).stderr(Sink::Journal).tag(Res::Agent(chat_id)).on_adopt(OnAdopt::Keep)`. Кадры приходят как `Event::Proc { proc, event: ProcEvent::Frame(f) }`; `proc.tag()` говорит, чей это чат. Для HTTP-агента (SSE) — `cx.net()` не годится (ответ приходит целиком); `wasi:http` внутри `job` — но `job` возвращает один результат, промежуточных событий у него нет (см. G-job-progress). Рабочий обход: `spawn(cmd("curl").args(["-N", "-sS", url]))` с `Framing::Lines` — токены как строки SSE.
- *Панель.* `ui.tabs(Part::Root, chats…)` — вкладка на чат (`tab(part, d!(title)).closable()`), внутри `ui.split` из транскрипта и формы/ввода. Транскрипт — вот где больно. Два варианта, оба с изъяном:
  1. `ui.log(Part::Transcript(id)).channel(ch).follow().input(field::line("say", m!(f_say)))` где `ch = cx.journal().open("chat/<id>", 5000)` и каждый токен уходит `cx.journal().write(ch, Level::Info, token)`. Ввод человека приходит `ViewEvent::Stdin { part, text }` — slash-команды разбираются тут же. Но канал журнала — **кольцо строк**: токен без `\n` не виден до конца абзаца (G-stream-partial), а `write` — это `target` + `message` + `fields`, а не «дописать к последней строке».
  2. `ui.text(Part::Transcript(id)).lines(messages…)` с `line().strong(role).mono(code)`. Видно каждый токен (модель обновляется, `dirty` сам, снимок не чаще 30/с), но `text.publish` — **полная публикация** списка строк на каждый снимок, а не патч по ключу (G-text-patch), и весь транскрипт упирается в потолок снимка 128 КиБ / 2000 узлов (PL11) уже на среднем чате. Заголовки, ссылки, таблицы, изображения в ответе — `text` этого не умеет (G-richtext).
- *Slash-команды и `!`.* `ViewEvent::Stdin { text }` → `if text.starts_with('/')`; `!cmd` → `cx.sessions().create(cmd("bash").args(["-lc", rest]).cwd(root)).tag("chat", id).reuse().start()` + `cx.view(view).reveal_session(s)`; результат в чат через `cx.sessions().tail_channel(s, 50)` (свой — можно).
- *Контекст.* Файл/папка — `field::path("ctx", ..)` в форме `Part::Attach`, чтение `std::fs` (каталоги проекта из `dirs` манифеста). «Вывод терминала» — только своих сессий (`tail_channel`); экран терминала человека плагину не виден: `agents` даёт `info`, не экран (G-read-screen, граница). «Проблемы» — нет источника, кроме другого плагина (нет межплагинной шины; не считаю дырой, это «нет редактора»).
- *История и сессии.* `cx.store().set("chats", &self.chats)` после каждого сообщения; вкладки на чат; поиск — `.search()` у `log`.
- *Модель.* `ui.form(Part::Settings, [field::select("model", m!(f_model), MODELS)])` или переключатели `act(Act::Model(m)).on(self.model == m)`.
- *Действия на блоке кода.* «Копировать» — буфера обмена у плагина нет (G-clipboard); единственный люк — `ui.detail(..).pair(k, v).copy()`, то есть каждый блок кода как пара в `detail`. «Вставить в терминал» — только в свою сессию (`send_text`), в терминал, где человек сейчас работает, — нельзя (G-send-foreign; D40 обещал `send-text` по явному `session-id`, контракт исследования сузил до своих).
- *Стоп генерации.* `proc.signal(Signal::Int)`; `Exited` с `Outcome::Cancelled` — вердикт хоста.
- *Уведомления.* `cx.shell().notify(Tone::Info, m!(answer_ready))`; дойдёт ли до ОС — политика GUI (D40: `emit` не системное уведомление). Голос — F1, фаза 2.
- *Зависание.* Агент молчит — панель жива, `Exited` не пришёл; плагин ставит `cx.timer().after(ms(60_000), Alarm::Silent(id))` и рисует `ui.notice(Notice::Silent(id), Tone::Warning, m!(agent_silent)).action(act(Act::Stop, ..))`. Карточка плагина показывает живой процесс `agent#3` и кнопку «погасить».

```rust
Event::Proc { proc, event: ProcEvent::Frame(f) } => if let Some(Res::Agent(id)) = proc.tag() {
    let ev: StreamEvent = serde_json::from_slice(f.bytes())?;          // {"type":"content_block_delta","text":".."}
    match ev { StreamEvent::Delta { text } => self.chat_mut(&id).append(&text),   // ui.text: виден токен, снимок целиком
               StreamEvent::Done => self.chat_mut(&id).flush_line(cx) }         // ui.log: видно только здесь
}
ViewEvent::Stdin { part: Part::Transcript(id), text } if text.starts_with('!') =>
    self.run_in_shell(view, &id, &text[1..], cx)?,
```

**Чего не хватает**
- **G-stream-partial.** Нужно: показать строку, которая ещё не кончилась, и дописывать к ней. Обход: `ui.text` с полным снимком (см. ниже) или ждать `\n`. Тип: недостающая возможность хостового ресурса (канал журнала принимает только целые строки). Замечание: `log` переиспользует движок терминала, а процесс с `Framing::Raw` уже пишет байты в свой канал — что видно между переводами строк, не сказано нигде; проверить спайком.
- **G-text-patch.** Нужно: транскрипт из тысяч строк, меняется хвост, 30 снимков/с. Обход: держать в `text` только последние N строк, остальное в `log`. Ужасно: две части на один разговор. Тип: недостающая возможность архетипа (`text.publish` без патча; у `line` уже есть `key`, диффить есть по чему).
- **G-richtext.** Нужно: заголовки, ссылки, блоки кода с копированием, таблицы, картинки. Обход: `strong`/`mono`/`indent` + таблицы как `ui.table`. Тип: недостающий архетип (`markdown`).
- **G-job-progress.** Нужно: `job` с `wasi:http`-стримом, отдающий промежуточные куски. Обход: `curl -N` процессом. Тип: недостающее событие (`Event::Job { job, event: Progress(bytes) }`).
- **G-read-screen.** Нужно: приложить вывод терминала человека. Обхода нет. Тип: граница molf (плагин не читает чужие терминалы). Для чат-панели это половина ценности контекста.
- **G-clipboard.** Тип: граница/фаза 2 (F3), обход через `detail.pair().copy()`.
- **G-send-foreign.** Тип: расхождение контракта с D40; обход — своя сессия с `reveal_session`.

**Вердикт: частично.** Каркас (процесс с кадрами, вкладки, форма, история, стоп) ложится хорошо; сам транскрипт — потоковый, размеченный, длинный — не помещается ни в `log`, ни в `text`.

---

## 2. WakaTime

Источник: `github.com/wakatime/vscode-wakatime`.

**Что делает**
- автоматический учёт времени по активности в редакторе: heartbeat в API раз в ~2 мин или при смене файла/проекта через `wakatime-cli`;
- определение проекта (git, папка) и ветки, язык файла;
- строка состояния «сегодня: 3 ч 12 мин» (вкл/выкл, положение, приоритет);
- запрос API-ключа при первом запуске, хранение; `WAKATIME_API_KEY` из окружения;
- команды: API key, Dashboard (ссылка), Debug, Disable/Enable;
- proxy, `~/.wakatime.cfg`, `~/.wakatime/wakatime.log`, страница статуса плагина;
- работа через SSH-remote.

**На нашем API**

- *Heartbeat.* `cx.process().run(cmd("wakatime-cli").args(["--entity", cwd, "--entity-type", "app", "--project", name, "--plugin", "molf/0.1"])).timeout(ms(10_000)).label("heartbeat").then(..)`; `wakatime-cli` сам шлёт в API, кладёт офлайн-очередь, читает `~/.wakatime.cfg`. Скачать бинарь — `cx.download().url(..).sha256(..).unpack(Unpack::Zip).executable().tag(Res::Cli)`.
- *Что считать активностью.* Вот дыра. Расширение шлёт heartbeat, когда человек печатает или переключил файл. У нас: `cx.agents().list()` (все сессии, `cwd`, `alive`), `Event::Agent(AgentEvent::State { .. })` (агент начал/ждёт/кончил) — это активность *агента*, не человека. Какая сессия в фокусе, в каком окне, печатал ли кто-нибудь — плагину не видно (G-focus, G-activity). Панель WakaTime не нужна, значит `cx.views()` пуст и `Context` брать неоткуда. Обход: считать «активным» проект последней сессии, у которой менялось состояние агента, и слать heartbeat по `cx.timer().every(ms(120_000), Alarm::Beat)` пока есть `alive` сессии — это учёт времени *агентов*, а не человека; для WakaTime это подмена продукта.
- *Ключ.* `cx.secrets().set("wakatime/key", ..)` из `field::secret` формы; но у плагина без панели формы негде показать — нужна панель ради одного поля, либо `HostEvent::Command(Act::SetKey)` + … форма всё равно живёт только в `render`. Ключ через `~/.wakatime.cfg` руками — обход.
- *Строка состояния.* `ui.status([status::item("wk").icon(icon::CLOCK).text(m!(today, span = total))])` — но `render` зовётся только для представлений, а `status.publish(view, ..)` адресован представлению. У плагина без панели `render` не вызывают вовсе (G-status-headless: `design.md` обещает «элемент полосы состояния это `ui.status`» для не-панельных плагинов, контракт этого не даёт). «Сегодня» — `cx.net().get("https://api.wakatime.com/api/v1/users/current/summaries?range=Today").bearer(&key)` раз в 5 мин.
- *Dashboard.* `act(Act::Dashboard, m!(dashboard)).link(|_| URL)` или `cx.shell().open_url` из `HostEvent::Command`.
- *Debug/лог.* `log::debug!` в канал плагина, панель «Журнал» — лучше, чем у оригинала.
- *Зависание.* `wakatime-cli` завис — `run` с `timeout` даёт `Outcome::TimedOut`, строка в журнале; ничего не приглушается, `run` не блокирует.

```rust
Event::Agent(AgentEvent::State { session, .. }) => {          // единственный сигнал «что-то живое»
    let info = cx.agents().info(session)?;
    self.last = Some((info.cwd.clone(), cx.now()));            // суррогат «активного проекта»
}
Event::Timer(Alarm::Beat) => if let Some((cwd, at)) = &self.last {
    if cx.now() - *at < mins(15) { self.beat(cwd, cx) }        // «человек что-то делал» — догадка
}
```

**Чего не хватает**
- **G-focus.** Нужно: какая сессия/проект сейчас в фокусе у человека (окно, сессия, cwd), изменение — событием. Обход: суррогат из событий агентов, неверный по смыслу. Тип: недостающее событие/ресурс. D40 отверг «активную сессию» как *цель* действия (`send_to_active`); наблюдение фокуса — другой вопрос, и его надо задать владельцу отдельно, с правом `focus:read` в карточке.
- **G-activity.** Нужно: «человек нажимал клавиши в сессии X» (склеенно, раз в секунду, без содержимого). Обхода нет. Тип: недостающее событие; приватность — решение владельца.
- **G-status-headless.** Нужно: элемент строки состояния у плагина без представлений. Обход: объявить панель-пустышку. Тип: недостающая возможность (`status.publish` привязан к `view-id`, `render` зовётся по представлениям).
- Форма без панели — та же природа: ввод ключа у не-панельного плагина. Считаю частью G-status-headless (не-панельный плагин лишён `Ui` целиком).

**Вердикт: частично.** Heartbeat, ключ, ссылка и лог — есть; самого сигнала «что делает человек» у плагина нет, и без него это учёт агентов, а не WakaTime.

---

## 3. Settings Sync (расширение Shan Khan; встроенный Settings Sync аналогичен)

Источник: `github.com/shanalikhan/code-settings-sync`.

**Что делает**
- синхронизирует settings, keybindings, launch, snippets, список расширений, workspaces, произвольные файлы;
- хранилище — GitHub Gist (создаёт сам или выбирает существующий), GitHub Enterprise;
- вход через браузер (OAuth) или личный токен;
- Upload / Download руками (горячие клавиши), Force Upload / Force Download;
- Auto-upload при изменении файлов, Auto-download при старте;
- исключения файлов/настроек, игнор расширений, прагмы `@sync host= os= env=`;
- сводка после синхронизации (какие файлы/расширения затронуты), «тихий» режим;
- сброс, публичные gist для команды.

**На нашем API**

- *Что синхронизировать.* Файлы конфигурации molf: `settings.toml`, `keymap.toml`, `plugins/*`… `cx.settings()` даёт только `plugins.<id>.*`, `cx.paths()` — только каталоги плагина. Файлы ядра плагину не предопены (G-config-files). Обход в доверенной модели: `cx.process().run(cmd("cat").args([path]))` и `cmd("cp")` — работает, потому что `process = true` даёт права пользователя демона, и выглядит именно так плохо, как звучит. Атомарная запись поверх файла ядра — `molf::fs::write_atomic` по пути, если путь виден.
- *Gist.* `#[molf::job] fn push(cx: &JobCx, files: Vec<(String, String)>) -> Result<String>` — `cx.http().patch(gist).bearer(&token).json(..)`; pull — `get` + сравнение. Вся цепочка «список файлов → hash → запрос → запись» в `job`, панель не стоит.
- *Auth.* Токен — `field::secret` + `cx.secrets().set("gist/token", ..)`. OAuth через браузер — у GitHub есть **device flow**: `cx.net().post("https://github.com/login/device/code")` → показать код в `ui.detail(..).pair(m!(code), d!(code)).copy()` и `act().link(verification_uri)` → опрос `cx.timer().every(ms(interval*1000), Alarm::PollToken)` → `secrets().set`. Слушатель редиректа не нужен — это единственное расширение из списка, где OAuth ложится целиком (для Spotify и Slack — нет, см. G-oauth-listener).
- *Auto-upload.* `cx.watch(config_dir).include(["*.toml"]).debounce(ms(2_000)).tag(Res::Cfg)` → `Event::Watch` → `job(push)`. Вотчер на любой путь — хостовый, права на чтение самих файлов — G-config-files.
- *Auto-download при старте.* `HostEvent::Started { cold: true }` → `job(pull)`.
- *Конфликты.* Сравнение `updated_at` gist с локальным `mtime`, `ui.table(Part::Diff)` с колонками файл/локально/удалённо/действие и `act(Act::TakeRemote).at(ROW)`, `act(Act::ForceUpload).danger().confirm(..)`.
- *Сводка.* `ui.table(Part::Summary)` после `then`; «тихий режим» — не звать `cx.shell().notify`.
- *Прагмы.* Своя обработка текста, `cx.platform().os`.
- *Зависание.* `job` висит на сети — панель жива, карточка плагина «ждёт `PATCH api.github.com/gists/..` 12 с»; `.timeout(ms(30_000))` у запроса.
- *Список плагинов.* Аналог «списка расширений» — установленные плагины molf; читать нечем, кроме каталога плагинов на диске (снова G-config-files).

```rust
Event::Timer(Alarm::PollToken) => cx.net().post(TOKEN_URL).json(&device_req)?.timeout(ms(10_000))
    .then(|this, cx, res| match res?.json::<TokenRes>()? {
        TokenRes::Ok { access_token } => { cx.secrets().set("gist/token", &access_token)?; cx.timer().cancel(Alarm::PollToken); Ok(()) }
        TokenRes::Pending => Ok(()),                        // "authorization_pending": ждём следующий тик
        TokenRes::SlowDown => { cx.timer().every(ms(this.interval += 5_000), Alarm::PollToken); Ok(()) }
    });
```

**Чего не хватает**
- **G-config-files.** Нужно: читать и атомарно писать файлы настроек и раскладки ядра, получать событие об их изменении, знать список установленных плагинов. Обход: `cat`/`cp` процессом — работает, некрасиво и невидимо в правах (в карточке будет только `proc`). Тип: недостающий хостовый ресурс (или `dirs` манифеста с путём к каталогу конфигурации демона + `HostEvent::CoreConfigChanged`).
- **G-oauth-listener** — здесь обойдён device flow; отмечаю как «задет, обход есть».

**Вердикт: частично.** Gist, auth, конфликты, авто-режимы — целиком; но сам предмет синхронизации — файлы ядра — плагин видит только через `cat`.

---

## 4. Live Server

Источник: `github.com/ritwickdey/vscode-live-server`.

**Что делает**
- запускает локальный HTTP-сервер для папки (root настраивается), live reload при изменении файлов (инъекция скрипта в HTML, WebSocket к браузеру);
- кнопка «Go Live» в строке состояния (старт/стоп), горячие клавиши, команды палитры;
- открывает браузер (любой, через командную строку), порт, host `localhost`/`127.0.0.1`, HTTPS, proxy, CORS;
- исключение файлов из отслеживания, multi-root, доступ по WLAN с телефона;
- подключение отладчика Chrome, интеграция с Browser Preview.

**На нашем API**

- *Сервер.* В госте слушать нельзя (`wasi:sockets` отвергнут). Значит сервер — внешняя программа: `cx.process().spawn(cmd("live-server").args(["--port", &p, "--no-browser", &root])).stdout(Framing::Lines).stderr(Sink::Journal).group().tag(Res::Server(root)).on_adopt(OnAdopt::Keep).label("live-server")`. Live reload, инъекция скрипта, WebSocket к браузеру — всё внутри `live-server`/`browser-sync`; плагин — пускатель. `programs = ["live-server"]` в манифесте как описание.
- *Go Live.* `ui.status([status::item("live").icon(icon::GLOBE).text(m!(port, port = p)).tone(Tone::Success).action(act(Act::Toggle, ..))])` — на панели, потому что `status` привязан к представлению (G-status-headless, если панели не хотелось). Порт занят — `Exited` с `code != 0` и строка stderr в канале процесса; `ui.notice(Notice::PortBusy, Tone::Error, ..).body(d!(stderr))`.
- *Открыть браузер.* `cx.shell().open_url(format!("http://127.0.0.1:{p}/"))`; «любой браузер через CLI» — `cx.process().run(cmd(&cfg.browser).args([url]))`.
- *Root, порт, https, proxy, исключения.* `#[derive(Settings)] struct Cfg { port, root, https, ignore: Vec<String> }` → аргументы программы; `HostEvent::Config` → перезапуск процесса (`signal(Term)` → `Exited` → `spawn`).
- *Multi-root.* Тег `Res::Server(root)` на проект, `cx.views().any_on(&root)`; закрыли последнюю панель проекта — `cx.timer().after(mins(1), Alarm::Linger(root))`, потом `signal_by_tag`.
- *Отладчик Chrome, Browser Preview.* Нет аналога (нет отладчика и встроенного браузера) — граница, не дыра.
- *Зависание.* Процесс жив, но не отвечает — плагин этого не знает; можно `cx.net().get(url).timeout(ms(2_000))` раз в 10 с как health-check (сеть к `127.0.0.1` в allowlist манифеста — надо разрешить явно) и `Tone::Warning` на статусе.

```rust
fn go_live(&mut self, root: &Path, cx: &mut Cx<Self>) -> Result<()> {
    let s = cx.process().spawn(cmd("live-server").args(["--port", &self.cfg.port.to_string(), "--no-browser"]).cwd(root))
        .stdout(Framing::Lines).stderr(Sink::Journal).group()
        .tag(Res::Server(root.into())).on_adopt(OnAdopt::Keep).label("live-server").start()?;
    if !s.adopted { cx.timer().after(ms(1_500), Alarm::Open(root.into())) }   // дать серверу подняться
    self.servers.insert(root.into(), s.proc); Ok(())
}
```

**Чего не хватает**
- **G-listen.** Нужно: принять входящее TCP/HTTP-соединение в госте (свой сервер, свой live reload). Обход: внешняя программа (sidecar) — чистый, если она есть у человека; расширение целиком написано на JS в госте, у нас так нельзя. Тип: намеренная граница molf (нет сокетов в госте). Предложение — не сокеты, а задокументированный паттерн «sidecar с кадрами» и, возможно, готовый статический бинарь в `download`.
- **G-status-headless** — задет.

**Вердикт: в основном.** Как пускатель `live-server` с кнопкой и браузером — полностью; как реализация сервера — невозможно по границе.

---

## 5. Markdown Preview Enhanced («просмотреть файл и следить за ним»)

Источник: `github.com/shd101wyy/vscode-markdown-preview-enhanced`.

**Что делает**
- рендер markdown: заголовки, ссылки, картинки, таблицы, блоки кода с подсветкой, сноски, TOC;
- математика (KaTeX/MathJax), диаграммы (Mermaid, PlantUML, Graphviz, Vega, D2, …), исполняемые code chunks;
- автоматическая синхронизация прокрутки редактора и превью; блокировка превью от обновления;
- экспорт в PDF/HTML/ebook, pandoc, режим презентации;
- импорт файлов, front matter, темы, zoom, загрузка картинок на imgur/sm.ms.

**На нашем API**

- *Следить за файлом.* `ViewEvent::Opened { context }` → `cx.watch(dir).include([name]).debounce(ms(200))` → `Event::Watch` → `std::fs::read_to_string` → перерисовать. Выбор файла — `field::path("file", ..)` или `ui.list(Part::Files)` с деревом по `parent`/`lazy` из `ls`.
- *Рендер.* Единственный люк — `ui.text(Part::Doc).lines(..).wrap()`. Что можно: заголовки как `line().strong(..)`, абзацы `body`, блоки кода `mono` с `indent(1)`, списки через `indent`, таблица — вынести отдельной частью `ui.table(Part::Tbl(n))`… но `text` не умеет вставить другую часть посреди себя; композиция только `split`/`tabs`, то есть таблица под документом, а не в нём. Ссылки — у `line` есть `actions: list<string>`, ссылающиеся на объявленные действия с `href` — одно действие на ссылку, `Act::Link(n)` с `.link(..)`, сотни действий на документ; кликается как кнопка строки, не как ссылка в тексте. Картинки — нет (G-images). Формулы, диаграммы — нет; Mermaid можно прогнать через `mmdc` в PNG… и показать негде. Подсветка синтаксиса — только `mono` (G-richtext).
- *Scroll sync.* Редактора нет; «следить за изменением» — прокрутку хранит окно по `key` строки (`line().key(..)`), после перерисовки позиция сохраняется, если ключи стабильны (ключ = хеш абзаца). «Заблокировать превью» — `act(Act::Lock).on(self.locked)`, при `locked` игнорировать `Watch`.
- *Экспорт.* `cx.process().run(cmd("pandoc").args([...]))` в `job`; результат — `cx.shell().notify` + `open_url(file://…)`. Это ложится целиком.
- *Загрузка картинок.* `cx.net().post(imgur)` — тело `list<u8>`, файл читается `std::fs`; ок.
- *TOC.* `ui.list(Part::Toc)` + `ui.split`; клик по пункту → нет «прокрутить к строке» у части (события viewport вырезаны, а команды «scroll to key» не было никогда) — мелкая дыра, отношу к G-richtext.
- *Зависание.* Ничего долгого; `pandoc` в `job` с таймаутом.

```rust
fn render_md(&self, ui: &mut Ui) {
    ui.text(Part::Doc).wrap()
        .actions(self.links.iter().enumerate().map(|(i, l)| act(Act::Link(i), d!(&l.text)).link(move |_| l.href.clone())))
        .lines(self.blocks.iter().map(|b| match b {
            Block::Heading(t) => line().key(h(t)).strong(d!(t)),
            Block::Para(runs) => line().key(h(runs)).body(d!(text_of(runs))).actions(link_ids(runs)),   // ссылки — кнопки строки
            Block::Code(c)    => line().key(h(c)).indent(1).mono(d!(c)),
            Block::Image(_)   => line().dim(m!(image_omitted)),                                        // нечем
        }));
}
```

**Чего не хватает**
- **G-richtext.** Нужно: архетип для размеченного текста — заголовки, инлайн-ссылки, инлайн-код и блоки кода с подсветкой и копированием, таблицы внутри потока, цитаты, списки. Обход: `text` + отдельные `table` — читаемо для README, непригодно для документации. Тип: недостающий архетип. Предложение: `ui.markdown(part).source(Source::File(path) | Source::Text(..))` — рендерит хост, снимок несёт путь/текст, а не разметку.
- **G-images.** Нужно: показать картинку из файла/URL. Обхода нет. Тип: недостающий архетип/поле; размер и байты мимо снимка (как у `log` — ссылка на файл).
- Математика, диаграммы, презентация — намеренно не считаю: это не про наш API, а про отсутствие браузера в molf (вижен: «никакого встроенного браузера»).

**Вердикт: частично.** Следить за файлом и перерисовывать — целиком; сам рендер markdown упирается в отсутствие архетипа.

---

## 6. CodeTour

Источник: `github.com/microsoft/codetour`.

**Что делает**
- запись и проигрывание экскурсий по коду: шаги с текстом, привязанные к файлу и строке, к папке, к выделению или без привязки («content step»);
- файлы `.tours/*.tour` (JSON), заголовки, описания, «primary tour», предложение при первом открытии workspace, цепочки туров (Next Tour);
- markdown в шагах: ссылки, картинки, блоки кода с «Insert Code», ссылки на шаги `[#2]`, на другие туры, `command:`-ссылки;
- shell-команды `>> cmd` — выполняются в терминале при показе шага;
- привязка тура к git ref (ветка/коммит/тег), read-only при несовпадении;
- экспорт в автономный файл с вложенным кодом, gist через GistPad;
- дерево туров в Explorer, элемент строки состояния с прогрессом, `ctrl+←/→`, маркеры в gutter;
- условная видимость `when`, API для расширений.

**На нашем API**

- *Файлы туров.* `std::fs::read_dir(root.join(".tours"))` + `cx.watch(root).include([".tours/**"])` → `ui.list(Part::Tours)` с `row(tour).lazy()` → `ViewEvent::Expand` → строки-шаги с `parent`. Ключ строки — `tour/step`.
- *Проигрывание.* `act(Act::Play, ..).key("enter").at(ROW)`; текущий шаг в `ui.detail(Part::Step).title(d!(step.title)).pair(m!(file), d!(path:line)).body(Part::Text).actions([act(Act::Prev).key("left"), act(Act::Next).key("right"), act(Act::End)])`. Прогресс — `ui.status([status::item("tour").text(m!(progress, n = i, total = k))])`.
- *Текст шага.* markdown → `ui.text` (G-richtext, как в №5; картинки G-images).
- *Показать файл в строке.* Редактора нет. Что можно: выдержку кода — прочитать файл, показать `mono`-строки `line-3..line+10` с `.strong()` на целевой; и «открыть в редакторе» — `cx.sessions().create(cmd(editor).args([format!("+{line}"), path]).cwd(root)).tag("tour", "editor").reuse()` + `cx.view(view).reveal_session(s)`. У спеки уже есть «открыть файл сессией с `$EDITOR`» в панели «Журнал» — но плагину этот путь не отдан, каждый автор соберёт свой (G-open-file).
- *Shell-команды `>>`.* В *свою* сессию — `send_text(s, cmd).submit()` с `reuse()`; в терминал, где человек работает, — нельзя (G-send-foreign); для тура своя сессия «tour» даже лучше.
- *Insert Code.* Редактора нет — граница; обход: `.copy()` пары в `detail`.
- *Git ref.* `cx.process().run(cmd("git").args(["rev-parse", "--abbrev-ref", "HEAD"]).cwd(root)).call(ms(300))?` при открытии тура; несовпадение — `ui.notice(.., Tone::Warning, m!(tour_ref_mismatch, want = ref))`, действия записи `.enabled(false)`.
- *Запись.* `ui.form(Part::Record, [field::line("title"), field::path("file").file(), field::number("line").int(), field::multiline("text", .., 8)])` → `Submit` → `molf::fs::write_atomic(root.join(".tours/x.tour"), json)`; вотчер увидит свою же запись, перечитает — идемпотентно (как в swarm).
- *Primary tour при открытии.* `ViewEvent::Opened` — но только если панель открыта; «при первом входе в проект» без панели — снова G-focus (плагин не знает, что человек открыл проект). Обход: `cx.agents().list()` при `Started` — не то.
- *`when`-выражения, `command:`-ссылки, gutter-маркеры, API.* Граница (нет редактора, нет межплагинных команд).
- *Зависание.* Нечему; `git` под `call` с дедлайном.

```rust
ViewEvent::Action { id: Act::Next, .. } => {
    self.i += 1;
    let step = &self.tour.steps[self.i];
    if let Some(cmd_line) = step.shell.as_deref() {
        let s = cx.sessions().create(cmd("bash").cwd(&self.root)).tag("tour", "shell").reuse().start()?;
        cx.sessions().send_text(s, cmd_line).submit()?;
        cx.view(view).reveal_session(s);
    }
    self.excerpt = read_lines(&self.root.join(&step.file), step.line.saturating_sub(3)..step.line + 10)?;
}
```

**Чего не хватает**
- **G-open-file.** Нужно: «показать файл в строке N» одним вызовом, так, как это делает сама molf для журнала (`$EDITOR` в сессии). Обход: своя сессия + `reveal_session`, у каждого автора свой. Тип: недостающая функция `shell` (`open_path(path, line)`), а не архетип.
- **G-richtext**, **G-images** — текст шагов.
- **G-send-foreign** — `>>` в терминал человека; обход своей сессией здесь приемлем.
- **G-focus** — «primary tour при открытии проекта».

**Вердикт: в основном.** Туры, шаги, навигация, запись, git ref, shell-шаги — ложатся; «показать код» живёт выдержкой и сессией с редактором, что для терминального продукта честно.

---

## 7. Peacock

Источник: `github.com/johnpapa/vscode-peacock` (страница тонкая; полный список из документации: цвет title bar / activity bar / status bar / accent borders, избранные цвета, случайный цвет, отдельные цвета для Remote и Live Share, автоподбор контраста, lighten/darken, «surprise me on startup»; запись в `.vscode/settings.json`).

**Что делает**
- красит элементы оболочки (заголовок, панель активности, строка состояния, рамки) в цвет проекта, чтобы отличать окна;
- команды: выбрать из избранных, ввести свой, случайный, lighten/darken, сбросить;
- отдельные цвета для Remote/Live Share; авто-контраст текста;
- цвет пишется в настройки workspace, то есть переживает перезапуск и делится с командой;
- «surprise me» при запуске.

**На нашем API**

- Цвет проекта в molf — **свойство ядра**: P1–P4 (`docs/spec/projects.md`) — имя и цвет проекта задаёт человек, «порядок и цвет считает демон, окно рисует», точка цвета на вкладке (`windowing.md`). Плагину этот фасад не отдан: нет `projects` в импортах. PL10 — «ни цвета, ни пикселя», только тон из шести.
- Что можно: `ui.status([status::item("peacock").icon(icon::CIRCLE).tone(Tone::Accent)])` — один из шести тонов, не цвет; `cx.store()` со «своим» цветом, который никто не рисует; «surprise me» — `HostEvent::Started` + … некуда.
- Запись в файл проекта (`.molf/project.toml`?) — если у ядра цвет живёт в реестре демона, а не в файле проекта, писать некуда; если в файле — G-config-files.

**Чего не хватает**
- **G-project-colour.** Нужно: прочитать/установить цвет (и имя) проекта. Обхода нет. Тип: недостающий хостовый ресурс (`projects` фасад) — либо осознанно «нет»: раз цвет проекта — вещь, которой должно быть ровно одно, и её выбирает человек (P1–P4), плагину тут нечего делать, и Peacock как плагин не нужен. Владельцу: сказать это явно.
- Покраска оболочки произвольным цветом — **граница** (PL10).

**Вердикт: нет.** Вся ценность расширения — в том, что molf делает сама в ядре и не отдаёт плагину.

---

## 8. Pomodoro (лучший из найденных по фичам — «Pomodoro for Dev»; `lkytal.pomodoro` — только таймер в строке состояния)

Источник: `github.com/mbparvezme/pomodoro-vscode-extension`, маркетплейс `lkytal.pomodoro`.

**Что делает**
- таймер в строке состояния: тип сессии (работа/перерыв), остаток, значок; клик — пауза/продолжить, двойной — сброс;
- длительности работы/короткого/длинного перерыва, длинный после 4 помидоров;
- звук на границах сессий, свои файлы звуков; подтверждение перед сбросом;
- авто-пауза при простое, авто-продолжение при возврате фокуса в VS Code;
- команды палитры, настройки; у других расширений — уведомления и журнал сессий/статистика.

**На нашем API**

- *Таймер.* `cx.timer().every(ms(1_000), Alarm::Tick)` пока идёт; `self.ends_at: Moment`; остаток считается от `cx.now()`, не тиками (тики схлопываются). Конец — `cx.timer().after(remaining, Alarm::Done)`.
- *Строка состояния.* `ui.status([status::item("pomo").icon(icon::CLOCK).text(m!(work_left, span = self.ends_at - now)).tone(..).action(act(Act::Toggle, m!(pause)))])`. `span` едет числом — «24:59» соберёт хост. Клик — одно действие; «двойной клик» — нет, второе действие `Act::Reset` с `.confirm(..)` там же (у `status::item` одно `action`; сброс — в панель или команду палитры). Опять: без панели `render` не зовут — G-status-headless.
- *Уведомление.* `cx.shell().notify(Tone::Info, m!(break_time))`; ОС-уведомление — на усмотрение GUI (D40). Звук — нет ничего (G-sound; граница).
- *Простой.* «Человек ничего не делает 5 мин» — G-activity; «вернулся в окно» — G-focus. Обход: нет.
- *Журнал сессий.* `cx.store().set("log", ..)` + `ui.table(Part::Log).columns([.., col("at").moment(), col("took").span()]).facet("kind", ..)`; статистика — `cx.series(m!(s_focus), Unit::Millis, days(7), 500)` + `ui.chart(..).bars()`.
- *Переживание рестарта демона.* Таймер не ресурс с меткой, умирает с поколением; но `ends_at` в `store`, и `HostEvent::Started { cold }` перевзводит: `if ends_at > now { after(ends_at - now, Done) } else { Done сразу, с пометкой late }`. Ок — при условии, что часы `cx.now()` монотонны *между* поколениями (это хостовые часы `now-ms`, s64 — стенные? В `config.now-ms` не сказано, стенные это или монотонные; для «переживания» нужны стенные).
- *Зависание.* Нечему; при заморозке демона тики приходят с `skipped`, `ends_at` не врёт.

```rust
Event::Host(HostEvent::Started { .. }) => {
    let st: Saved = cx.store().get("pomo")?;
    if let Some(ends) = st.ends_at {
        let left = ends - cx.now();
        if left.as_millis() > 0 { cx.timer().after(left, Alarm::Done); cx.timer().every(ms(1_000), Alarm::Tick); }
        else { self.finish(cx, /*late*/ true)?; }
    }
}
```

**Чего не хватает**
- **G-status-headless.** Главная: таймер в строке состояния без панели.
- **G-activity**, **G-focus.** Авто-пауза/продолжение.
- **G-sound.** Звук. Тип: граница (нет аудио у плагина; F1 — микрофон у ядра, вывод звука нигде). Обход: `cx.process().run(cmd("paplay").args([wav]))` — трастовая модель это позволяет; отмечаю, не предлагаю.
- Уточнить `now-ms`: стенные или монотонные часы — для таймеров через рестарт.

**Вердикт: в основном.** Таймер, статус, уведомление, журнал, рестарт — есть; авто-пауза по простою — нет.

---

## 9. vscode-spotify (статус-бар управление плеером)

Источник: `github.com/ShyykoSerhiy/vscode-spotify`, `ShyykoSerhiy/vscode-spotify-auth`.

**Что делает**
- «сейчас играет» в строке состояния; кнопки play/pause, prev/next, volume ±, mute, shuffle, repeat; seek;
- тексты песен; плейлисты и треки, выбор;
- управление: macOS — AppleScript, Linux — D-Bus + pactl, Windows/Web — Spotify Web API (Premium);
- OAuth: команда `Spotify Sign In` → внешний auth-сервер (`vscode-spotify-auth`) → редирект на **временный локальный сервер расширения `http://localhost:8350`** с токенами; обновление токена;
- периодический опрос состояния плеера; настройки видимости/приоритета кнопок, горячие клавиши.

**На нашем API**

- *Статус.* `ui.status([item("np").icon(icon::MUSIC).text(d!(track)), item("prev").icon(..).action(act(Act::Prev, ..)), item("play").action(act(Act::Toggle, ..)), item("next")…])` — несколько элементов, каждый со своим действием; `text: option<message>` — трек как данные: `m!(np, track = d!)`? У `status.item.text` тип `message` (ключ каталога с аргументами) — трек передаётся аргументом `text(..)`: `m!(now_playing, artist = a, title = t)`. Ок. Без панели — G-status-headless.
- *Управление локально.* Linux: `cx.process().run(cmd("playerctl").args(["play-pause"]))`; macOS: `cmd("osascript").args(["-e", "tell application \"Spotify\" to playpause"])`. Состояние: `cx.timer().every(ms(2_000), Alarm::Poll)` → `run(cmd("playerctl").args(["metadata", "--format", "{{artist}} - {{title}}"]))` — только пока `cx.views().any_visible()`… у плагина без панели `views()` пуст; опрос вечен. Метка «ограничен: спавнов 30/мин» из карточки плагина — сюда как раз: 30 `run` в минуту при опросе раз в 2 с; политика лимита должна быть видна автору заранее.
- *Web API.* `cx.net().put("https://api.spotify.com/v1/me/player/pause").bearer(&tok)`; опрос `get(/me/player)` раз в 5 с; 429 → `res.header("Retry-After")` → `Backoff` из SDK; 401 → refresh: `post(accounts.spotify.com/api/token)` с `client_id`, `refresh_token` из `secrets`.
- *OAuth.* Authorization Code (PKCE): `cx.shell().open_url(authorize_url)` — и дальше нужен слушатель на `localhost:8350`, который примет `?code=`. В госте слушать нельзя (G-oauth-listener). Обход: sidecar `cx.process().spawn(cmd("python3").args(["-c", ONE_SHOT_HTTP])).stdout(Framing::Lines)` — 15 строк питона, печатает `code` и выходит; или sidecar на `nc -l`. Работает, но каждый автор OAuth-плагина носит с собой свой мини-сервер, и это ровно то место, где утечка токена в журнал наиболее вероятна (строка stdout с `code=` попадёт в канал процесса — «известные форматы токенов вырезаются», код авторизации Spotify форматом не известен).
- *Плейлисты, поиск.* `ui.list(Part::Playlists)` с `lazy` → `Expand` → треки; `ui.form` поиска.
- *Тексты.* `ui.text` — прокручиваемый текст, `wrap()`; хватает.
- *Горячие клавиши.* Команды манифеста → `HostEvent::Command(Act::Next)`.
- *Зависание.* `playerctl` завис — `timeout` на `run`; API молчит — `timeout` на запросе, статус «…» с `Tone::Dim`.

```rust
fn sign_in(&mut self, cx: &mut Cx<Self>) -> Result<()> {
    let (verifier, challenge) = pkce();                                   // нужна энтропия, которой у гостя нет — см. G-random ниже
    let l = cx.process().spawn(cmd("python3").args(["-c", ONE_SHOT_HTTP, "8350"]))
        .stdout(Framing::Lines).stderr(Sink::Journal).tag(Res::Callback).label("oauth callback").start()?;
    self.listener = Some(l.proc);
    cx.shell().open_url(&authorize_url(&challenge))?;
    cx.timer().after(mins(5), Alarm::AuthTimeout); Ok(())
}
Event::Proc { proc, event: ProcEvent::Frame(f) } if proc.tag() == Some(Res::Callback) => {
    let code = parse_code(f.bytes())?;                                    // строка уже ушла в канал процесса — с кодом внутри
    cx.net().post(TOKEN_URL).form(&[("code", code), ("code_verifier", verifier)])?.then(|this, cx, r| { cx.secrets().set("spotify/refresh", &r?.json::<Tok>()?.refresh_token) });
}
```

Попутно: PKCE `code_verifier` — 43+ случайных байта; «джиттеру нужна энтропия, которой у гостя нет» (`sdk.md`). `wasi:random` в мире не назван. Если его нет — PKCE в госте не собрать вовсе, а без PKCE Spotify требует client secret в плагине. Отмечаю как G-random (маленькая, но блокирующая для любого OAuth).

**Чего не хватает**
- **G-oauth-listener.** Нужно: одноразово принять редирект `http://127.0.0.1:<port>/callback?code=…` и отдать query плагину, не показав его в журнале. Обход: sidecar-процесс (некрасиво, утечка в канал процесса). Тип: недостающий хостовый ресурс. Предложение: `cx.net().callback().path("/cb").timeout(mins(5)).then(|this, cx, q| ..)` — хост слушает на loopback на эфемерном порту, отдаёт URL для `open_url`, закрывает после первого запроса, query не пишет в аудит (или пишет с вырезанными значениями). Это не «сокеты гостю»: слушает хост, гость получает одно письмо.
- **G-random.** Нужно: криптографически случайные байты (PKCE, state). Тип: недостающий импорт (`wasi:random/random@0.2.0` в мир).
- **G-status-headless.**
- Лимит `run` 30/мин против опроса раз в 2 с — не дыра, а требование: документировать бюджеты до того, как их узнают из `limit(retry-after)`.

**Вердикт: в основном.** Управление, статус, опрос, Web API — ложатся; вход по OAuth без хостового приёмника редиректа делается только через sidecar.

---

## 10. Slack / Discord («Team Chat», karigari/vscode-chat)

Источник: `github.com/karigari/vscode-chat` (README; детали RTM/webview по документации расширения: дерево каналов и DM, webview-чат, непрочитанные, статус присутствия, «Sign In with Slack» через браузер с редиректом на сервер авторов).

**Что делает**
- вход в Slack через OAuth в браузере; Discord — экспериментально, токен;
- дерево каналов/DM/групп с числом непрочитанных; чат в webview, markdown и emoji;
- отправка сообщений; приём в реальном времени (Slack RTM/WebSocket);
- «тихие» уведомления о новых сообщениях; статус/присутствие;
- `/live share`, `/live end` — интеграция с Live Share; proxy.

**На нашем API**

- *Каналы.* `cx.net().get("https://slack.com/api/conversations.list").bearer(&tok)` → `ui.list(Part::Channels)` с `row(id).title(d!(name)).parent(kind).chips([d!(unread)])`; выбор → `Notify::SELECTION` → загрузить историю.
- *Чат.* Лучший вариант — `ui.log(Part::Chat(ch)).channel(self.chan[ch]).follow().search().input(field::line("say", ..))`, где `self.chan[ch] = cx.journal().open(&format!("slack/{ch}"), 2000)?` и каждое сообщение — `journal().write(ch, Level::Info, &format!("{user}: {text}"))` (лучше `fields([("user", u)])`). Ввод — `ViewEvent::Stdin` → `cx.net().post("chat.postMessage")`. Markdown/emoji в сообщениях — строка (G-richtext, слабо).
- *Приём в реальном времени.* Slack RTM/Socket Mode — WebSocket; в госте его нет (G-websocket, граница). Обходы: (а) опрос `conversations.history` для выбранного канала раз в 3–5 с — Tier 3 (50+/мин) ок для одного канала, для 20 каналов — нет; (б) sidecar `websocat wss://…` с `Framing::JsonLines` — работает, требует `websocat` у человека; (в) Slack Events API требует публичный URL — мимо.
- *Непрочитанные.* `tab(..).count(n)`, chips в строках, `ui.status([item("slack").icon(..).text(m!(unread, count = n))])` — панель нужна (G-status-headless).
- *Уведомления.* `cx.shell().notify(Tone::Info, m!(new_message, from = u))` — «тихие»: GUI решает сам; плагин не может сказать «без звука/только бейдж».
- *Присутствие.* `users.setPresence` POST по таймеру; «away, когда человек ушёл» — G-activity.
- *OAuth.* Slack — только Authorization Code с редиректом на HTTPS-URL; локальный `http://localhost` разрешён для dev-приложений. G-oauth-listener + G-random (state).
- *Live Share.* Нет аналога — граница.
- *Зависание.* sidecar молчит — `Exited`/тишина по таймеру → `ui.notice(.., m!(disconnected))` + backoff-переподключение (`Backoff::exponential`).

```rust
let ws = cx.process().spawn(cmd("websocat").args(["-t", &url])).stdin().stdout(Framing::JsonLines)
    .stderr(Sink::Journal).tag(Res::Socket).on_adopt(OnAdopt::Restart).label("slack socket").start()?;
Event::Proc { proc, event: ProcEvent::Frame(f) } if proc.tag() == Some(Res::Socket) => {
    let m: Envelope = serde_json::from_slice(f.bytes())?;
    if m.envelope_id.is_some() { proc.write(&ack(&m))?; }                 // Socket Mode требует ack
    if let Some(msg) = m.message() { cx.journal().write(self.chan[&msg.channel], Level::Info, &msg.text); self.unread[&msg.channel] += 1; }
}
```

**Чего не хватает**
- **G-websocket.** Нужно: долгоживущее исходящее WebSocket-соединение с кадрами в обе стороны. Обход: sidecar `websocat` — та же форма, что `proc` с `JsonLines`. Тип: намеренная граница (сокеты), но форма ресурса у нас уже есть: «запрос плюс события» с кадрами. Предложение: `cx.net().socket(url).frames(Framing::JsonLines)` как ещё один ресурс с `tag`/`on_adopt`, TLS и allowlist у хоста — фаза 2, но шов записать сейчас.
- **G-oauth-listener**, **G-random**, **G-richtext**, **G-status-headless**, **G-activity** (присутствие).

**Вердикт: частично.** Отправка, список, история, чат-как-лог с полем ввода — хорошо; «в реальном времени» и вход — только через sidecar.

---

## 11. GitHub Notifications (maxbet1507/github-notifications и подобные)

Источник: `github.com/maxbet1507/github-notifications`; REST API уведомлений GitHub.

**Что делает**
- опрос `GET /notifications` раз в 60 с;
- колокольчик в строке состояния с числом непрочитанных;
- список уведомлений (по клику или из палитры), открыть PR/issue в браузере;
- (в других вариантах) отметить прочитанным / все прочитанными, фильтр по причине и репозиторию;
- логин/пароль или токен в настройках.

**На нашем API**

- *Опрос.* `cx.timer().every(ms(60_000), Alarm::Poll)` → `cx.net().get("https://api.github.com/notifications").bearer(&tok).header("If-Modified-Since", last).timeout(ms(10_000)).then(..)`; `304` → ничего; `X-Poll-Interval` из `res.header()` → перевзвести `every` с тем же тегом (заменяет). 403 rate limit → `Backoff`.
- *Список.* `ui.table(Part::Inbox).columns([col("repo"), col("title"), col("reason").chip(), col("at").moment()]).facet("reason", m!(f_reason), REASONS).facet("repo", ..).sort("at", Desc).actions([act(Act::Open, ..).link(|r| r.html_url.clone()).key("enter").at(ROW), act(Act::Read, ..).at(ROW), act(Act::ReadAll, ..).confirm(..)])`, строки по `thread.id`, `facet("reason", reason)`. Ключ — `thread.id`, обновления — SDK диффит по ключу, на провод патч.
- *Открыть в браузере.* `subject.url` — API-URL, не html; конвертация `/repos/o/r/pulls/1` → `github.com/o/r/pull/1` строкой (как делают все).
- *Прочитано.* `cx.net().patch(format!("…/notifications/threads/{id}"))` (PATCH нет в перечисленных методах `cx.net()` — `get/post/put`; в контракте `method: string`, значит SDK должен дать `.request("PATCH", ..)` — мелочь, отметить).
- *Бейдж.* `ui.status([item("gh").icon(icon::BELL).text(m!(unread, count = n)).action(act(Act::Show, ..))])` — панель нужна (G-status-headless). `tab(..).count(n)`.
- *Новые.* Разница множеств `id` → `cx.shell().notify(Tone::Info, m!(new_notifications, count = k))`, не чаще раза в опрос.
- *Токен.* `field::secret("token")` → `secrets().set`; логин/пароль — не поддерживать.
- *Зависание.* API молчит — `timeout`, статус `Tone::Dim` со `moment(last_ok)`; карточка плагина «ждёт `GET api.github.com/notifications`».

```rust
.then(|this, cx, res| {
    let res = res?;
    if let Some(s) = res.header("X-Poll-Interval") { cx.timer().every(ms(s.parse::<u64>()? * 1000), Alarm::Poll); }
    if res.status() == 304 { cx.clean(); return Ok(()) }              // ничего не менялось: снимок не нужен
    let fresh: Vec<Thread> = res.error_for_status()?.json()?;
    let new = fresh.iter().filter(|t| !this.seen.contains(&t.id)).count();
    if new > 0 { cx.shell().notify(Tone::Info, m!(new_notifications, count = new)); }
    this.threads = fresh.into_iter().map(|t| (t.id.clone(), t)).collect(); Ok(())
})
```

**Чего не хватает**
- **G-status-headless** — если хочется только колокольчик без панели.
- `cx.net()` без `patch/delete` в SDK-фасаде (контракт умеет) — не дыра, дописать.

**Вердикт: полностью** при наличии панели (а панель со списком здесь и есть продукт); без панели — упирается в G-status-headless.

---

## 12. 1Password (op CLI)

Источник: `1password.dev/vscode/`, `github.com/1Password/op-vscode`.

**Что делает**
- работает через `op` CLI ≥ 2.4 с **биометрической разблокировкой** (обязательна);
- выбор аккаунта и хранилища;
- секретные ссылки `op://vault/item/field`: «Get from 1Password» вставляет ссылку, «Save in 1Password» заменяет выделенное значение ссылкой (в т.ч. несколько сразу);
- генерация пароля с рецептом; открыть элемент в приложении 1Password;
- детект секретов в коде и `.env`, CodeLens с несекретными деталями;
- «Preview with secrets» — копия документа с подставленными значениями;
- в связке с CLI: `op run --env-file` / `op inject` — секреты в окружение процесса;
- кэш CLI, отладочный лог.

**На нашем API**

- *CLI.* `cx.process().run(cmd("op").args(["read", "op://dev/db/password"])).timeout(ms(30_000)).then(..)` — `stdout` и есть секрет. Здесь первая неприятность: вывод процесса **всегда** идёт в канал журнала процесса («без сотрудничества автора»), и вырезаются только секреты из `secrets.get` и «известные форматы токенов». Пароль базы известного формата не имеет — он ляжет в `daemon.log`? (Файл — «вывод процессов в файл не пишется», кольцо — в памяти и в панели «Журнал».) Значит `op read` через `run` показывает секрет в панели «Журнал» всем окнам. Нужен `run(..).quiet()`/`Sink::None` для stdout или пометка «результат — секрет» (G-secret-env, половина).
- *Биометрия.* `op` разблокируется через приложение 1Password (IPC к десктоп-приложению того же пользователя). Демон molf — процесс того же пользователя, не сирота от сессии; на Linux `op` идёт к приложению через сокет — должно работать, но не проверено; если приложения нет — `op signin` хочет TTY: `cx.sessions().create(cmd("op").args(["signin"]))` + `reveal_session` — вот для этого сессии и есть. Хорошо ложится.
- *Аккаунт/хранилище.* `op account list --format json`, `op vault list --format json` в `job` → `field::select`.
- *Секретные ссылки, Save/Get из редактора, CodeLens, детект в коде, Preview.* Редактора нет — граница. Аналог у нас: панель `ui.list(Part::Items)` (по `op item list --format json`), `act(Act::CopyRef).at(ROW)` — «скопировать `op://…`» — буфер обмена (G-clipboard; `detail.pair(..).copy()` — обход, ссылка как пара).
- *Генерация пароля.* `op item create --generate-password=…` в `run`; результат не показывать, `secrets().set`? Не наш секрет — 1Password'а. Ок.
- *Открыть в приложении.* `cx.shell().open_url("onepassword://…")` — схема не http; разрешит ли хост — не сказано.
- *`op run` / inject в сессию.* Это главное для терминального продукта: `cx.sessions().create(cmd("op").args(["run", "--env-file", ".env", "--", "bash"]).cwd(root)).tag("op", "shell")` + `reveal_session` — секреты никогда не проходят через плагин, `op` сам подставляет. Отлично. Или в свой процесс: `cmd("npm").args(["start"]).env("DB_PASS", value)` — `env` принимает `String`; `Secret` пришлось бы развернуть, а аудит хоста пишет «программа и аргументы» — env-то пишет? Не сказано; если да — G-secret-env.
- *В сессию человека.* «Вставить `export DB_PASS=…` в текущий терминал» — G-send-foreign, и хорошо, что нельзя: экран сессии попадёт в хвост/скроллбэк.
- *Зависание.* `op` ждёт биометрию — `run` с `timeout(60_000)`, карточка плагина «ждёт `op read` 12 с» появляется только при `call`; при `then` — панель жива, `ui.notice(.., m!(waiting_unlock))` по своему таймеру.

```rust
fn shell_with_secrets(&mut self, view: ViewId, cx: &mut Cx<Self>) -> Result<()> {
    let root = self.root_of(view, cx);
    // Секреты не заходят в плагин: их подставляет `op`, а хвост экрана сессии плагин не читает
    let s = cx.sessions().create(cmd("op").args(["run", "--env-file", ".env", "--", &self.cfg.shell]).cwd(root))
        .tag("op", "env-shell").reuse().start()?;
    cx.view(view).reveal_session(s); Ok(())
}
```

**Чего не хватает**
- **G-secret-env.** Нужно: (а) `run`, чей stdout — секрет, не попадает в кольцо канала и в панель «Журнал»; (б) `cmd().env_secret(k, &Secret)` и `sessions.create(..).env_secret(..)`, чтобы аудит и канал маскировали значение; (в) значение, прочитанное из процесса, зарегистрировать как секрет для вырезания (`cx.secrets().mark(&s)`). Обход: `op run` — минует плагин целиком; для `env` — нет обхода. Тип: недостающая возможность ресурса `proc`/`sessions` + права.
- **G-clipboard** — копирование ссылки/пароля; обход `.copy()`.
- **G-send-foreign** — здесь граница уместна.
- Схемы URL кроме http(s) в `open_url` — уточнить.

**Вердикт: в основном.** Терминальная половина (`op run`, `op signin` сессией, список элементов) ложится лучше, чем в VS Code; редакторная половина — граница; утечка секрета в журнал через `run` — реальная дыра.

---

## 13. Version Lens / `npm outdated`

Источник: маркетплейс `pflannery.vscode-versionlens`.

**Что делает**
- для package.json, Cargo.toml, pubspec, composer, pom, requirements.txt, Gemfile, go.mod, csproj, Dockerfile показывает последнюю версию каждой зависимости (CodeLens), satisfies/latest/prerelease;
- клик — обновить версию в файле; переключатели release/prerelease, «показывать при старте»;
- OSV.dev: уязвимые версии подчёркиваются, подтверждение перед обновлением на уязвимую;
- кэш (3 мин), приватные реестры с авторизацией (`.npmrc` и т.п.), своя install-задача, логирование.

**На нашем API**

- *Файл.* `ViewEvent::Opened { context }` → `root = context.project_root()`; найти манифесты `std::fs`; `cx.watch(root).include(["package.json", "package-lock.json", "Cargo.toml", "Cargo.lock"]).debounce(ms(500))`.
- *Версии.* Либо `job`: `cx.process().run(cmd("npm").args(["outdated", "--json"]).cwd(root)).wait()` — npm сам знает `.npmrc` и приватные реестры (решает вопрос авторизации), либо `cx.net().get(registry/pkg)` на пакет — тут манифест `net` со статическим списком хостов не знает приватного реестра из `.npmrc` (G-net-allow-dynamic — известная, вынесена владельцу в `sdk.md`). `cargo outdated`, `pip list --outdated --format json` — то же.
- *Таблица.* `ui.table(Part::Deps).columns([col("name"), col("current"), col("wanted"), col("latest"), col("state").chip()]).facet("state", m!(f_state), [("ok",..),("minor",..),("major",..),("vuln",..)]).sort("state", ..).search().actions([act(Act::Upgrade, ..).at(ROW), act(Act::UpgradeAll, ..).confirm(..), act(Act::Prerelease, ..).on(self.pre), act(Act::Homepage, ..).link(|r| r.homepage.clone()).at(ROW)])`, строки по `manifest:name`.
- *Обновить.* `cx.process().run(cmd("npm").args(["install", &format!("{n}@{v}")]).cwd(root)).once(Once::Up(n, v)).timeout(ms(120_000)).label("npm install")` — идемпотентность у хоста; вывод в канал процесса, `ui.log(Part::Install).channel(..)` на вкладке. Или в сессию, чтобы человек видел `npm` живьём: `sessions().create(..)` — выбор автора.
- *Уязвимости.* `cx.net().post("https://api.osv.dev/v1/querybatch").json(&q)?` → `facet("state", "vuln")`, `tone(Tone::Danger)`; «подтверждение перед обновлением на уязвимую» — `.confirm(..)` статичен на действии, а нужен условный: два действия `Act::Upgrade` и `Act::UpgradeVuln.danger().confirm(..)`, строка ссылается на нужное через `row.actions([..])`. Ложится.
- *Кэш.* `cx.store().set("cache", ..)` с `Moment`; `HostEvent::Config` для TTL.
- *Открыть файл на строке зависимости.* G-open-file.
- *Зависание.* `npm outdated` на медленном реестре — `job`, панель жива; `.timeout`.

```rust
Event::Watch { .. } => cx.job(outdated, root.clone()).tag(Work::Scan).then(|this, _cx, rows| {
    this.deps = rows?.into_iter().map(|d| (format!("{}:{}", d.file, d.name), d)).collect();   // ключ = файл:пакет
    Ok(())
});
ViewEvent::Action { id: Act::Upgrade, rows, .. } => for k in rows {
    let d = &self.deps[&k];
    cx.process().run(cmd("npm").args(["install", &format!("{}@{}", d.name, d.latest)]).cwd(&self.root))
        .once(Once::Up(k.clone(), d.latest.clone())).timeout(ms(120_000)).label("npm install")
        .then(|_, _, out| { out?.check()?; Ok(()) });                  // вотчер увидит lockfile и пересканирует
}
```

**Чего не хватает**
- **G-net-allow-dynamic** (известная): приватные реестры из `.npmrc` не влезают в статический allowlist манифеста. Обход — делегировать `npm`/`cargo` (лучше по сути).
- **G-open-file** — «показать строку в манифесте».

**Вердикт: полностью** для «таблица + обновить» через нативные CLI; «lens в файле» — граница.

---

## 14. Python Environments (ms-python.vscode-python-envs)

Источник: маркетплейс `ms-python.vscode-python-envs`.

**Что делает**
- обнаруживает окружения: venv, conda, pyenv, poetry, pipenv, uv, системные; дерево окружений;
- создать (Quick Create / с версией и пакетами) и удалить окружение;
- назначить окружение папке/проекту (multi-root, mono-repo), автоопределение проектов по `pyproject.toml`/`setup.py`, шаблоны проектов;
- **терминал: создать активированный терминал, автоактивация при открытии нового терминала, правка shell startup для постоянной активации, деактивация**; bash/zsh/fish/PowerShell/CMD;
- установка/удаление пакетов (pip/conda), выбор менеджера пакетов;
- настройки: менеджеры по умолчанию, пути поиска.

**На нашем API**

- *Обнаружение.* `job(discover)`: `conda env list --json`, `uv python list`, `pyenv versions --bare`, поиск `.venv/` в проекте — `ui.list(Part::Envs)` с `row(id).parent(manager).title(d!(name)).subtitle(d!(python_version)).chips([..])`, менеджеры — корневые строки. Пути поиска — `Settings`.
- *Создать/удалить.* `ui.form(Part::Create, [field::select("manager"), field::line("name"), field::select("version"), field::multiline("packages")])` → `cx.process().run(cmd("uv").args(["venv", ..])).once(Once::Create(path))`; удалить — `rm -rf` под `.once` и `.confirm(..)`.
- *Активированный терминал.* `cx.sessions().create(cmd(shell).cwd(root).env("VIRTUAL_ENV", venv).env("PATH", format!("{venv}/bin:{path}"))).tag("py", env_id)` + `reveal_session` — своя сессия, полностью.
- *Автоактивация новых терминалов человека.* Вот дыра: сессии, которые создаёт **ядро** по Ctrl+T, плагину не подконтрольны — ни env, ни стартовая команда. Расширение VS Code делает это через `EnvironmentVariableCollection` (вклад в окружение всех новых терминалов) и/или через shell integration. У нас — нет вклада в окружение сессии (G-session-env-hook). Обход: «правка shell startup» — писать в `~/.zshrc`/`ZDOTDIR`-хук… molf ставит свой `ZDOTDIR` (T17) и дочитывает пользовательский `.zshenv`; плагин может подложить `source activate` в пользовательский rc — уродливо и глобально, не по проекту. Второй обход: `direnv`/`.envrc` в проекте (если у человека стоит direnv) — честнее.
- *Пакеты.* `pip install x` в сессии (видно живьём) или `run` с `ui.log(..).channel(..)`.
- *Проект по `pyproject.toml`.* `std::fs` + `cx.watch(root).include(["pyproject.toml", "setup.py"])`.
- *Строка состояния «текущее окружение».* `ui.status([item("py").icon(icon::PYTHON?).text(d!(name))])` — значок из закрытого словаря, `python` там вряд ли есть — рисуется без значка. Ок.
- *Зависание.* `conda` думает минуту — `job`, панель жива; создание окружения — `run` с `timeout(mins(10))` и `ui.notice(..).progress(..)` без чисел (`progress { done, total: None }` — как индикатор занятости).

```rust
fn activated_shell(&mut self, view: ViewId, env: &Env, cx: &mut Cx<Self>) -> Result<()> {
    let root = self.root_of(view, cx);
    let path = format!("{}/bin:{}", env.prefix, std::env::var("PATH").unwrap_or_default());   // PATH демона, не окна — T17 говорит, что это одно и то же
    let s = cx.sessions().create(cmd(&self.cfg.shell).cwd(root)
            .env("VIRTUAL_ENV", &env.prefix).env("PATH", &path).env("CONDA_PREFIX", &env.prefix))
        .tag("py-env", &env.id).reuse().start()?;
    cx.view(view).reveal_session(s); Ok(())
}
```

**Чего не хватает**
- **G-session-env-hook.** Нужно: объявить вклад в окружение (или стартовую команду) для новых сессий проекта/worktree, которые создаёт ядро, с отображением «активировано плагином X» в сессии и правом в карточке. Обход: `direnv` или правка rc — глобально и мимо molf. Тип: недостающий хостовый ресурс (`sessions.env_contribution(scope, vars)`), пересекается с D40/PL27 (фасад сессий) — спросить владельца, хочет ли он, чтобы плагин влиял на *чужие* сессии хотя бы так.

**Вердикт: в основном.** Всё, кроме автоактивации терминалов ядра; но именно она — половина ценности расширения.

---

## 15. SonarLint-подобный сканер (SonarQube for IDE)

Источник: `github.com/SonarSource/sonarlint-vscode`.

**Что делает**
- анализ на лету при открытии/правке файла; анализ всего workspace;
- список находок с серьёзностью и типом (bug/code smell/vulnerability/hotspot/taint), описание правила, quick fix, AI CodeFix;
- connected mode: привязка к SonarQube/SonarCloud, синхронизация профиля качества;
- детект секретов; исключения файлов;
- language server на Java (скачивает JRE), индикатор в строке состояния.

Читаю как «CLI-сканер (`semgrep --json`, `ruff --output-format json`, `sonar-scanner`, LSP-сервер) на изменение с фасетами».

**На нашем API**

- *Триггер.* Редактора нет: «при правке» = `cx.watch(root).include(["**/*.py", "**/*.rs"]).debounce(ms(500))` (умолчания исключений `target/`, `node_modules/`, `.git/` у хоста) → `Event::Watch { changes }` → сканировать только изменённые файлы.
- *Сканер разовый.* `cx.process().run(cmd("ruff").args(["check", "--output-format", "json", &files])).timeout(ms(60_000)).label("ruff").then(parse)`; `completion.stdout` ≤ 1 МиБ — на большом репо с тысячами находок урежется (`truncated`), надо `Sink::File` … у `run` файла нет, файл только у `spawn`; тогда `spawn` + `Framing::JsonLines` (semgrep умеет `--json-lines`?) или `--output file` и `std::fs`. Помечу как мелочь: `run` с потолком 1 МиБ на JSON-отчёты тесен.
- *Сканер долгий (LSP).* `cx.process().spawn(cmd("sonarlint-ls").args(..)).stdin().stdout(Framing::ContentLength).tag(Res::Ls(root)).on_adopt(OnAdopt::Restart)` + `molf::jsonrpc`; `textDocument/publishDiagnostics` — но LSP публикует диагностику по `didOpen`/`didChange`, которых у нас нет — надо слать `didOpen` для изменённых по вотчеру файлов с содержимым (читаем сами). Работает, как в `examples/lsp-diag`.
- *JRE.* `cx.download().url(jre_url).sha256(..).unpack(Unpack::TarGz).tag(Res::Jre)` — атомарно, с прогрессом в `ui.notice(..).progress(..)`.
- *Находки.* `ui.table(Part::Findings).columns([col("file"), col("line").number(), col("severity").chip(), col("type").chip(), col("rule"), col("message")]).facet("severity", ..).facet("type", ..).facet("file", ..).search().sort("severity", Desc).select(Select::Single)`, строки по `file:line:rule:hash(message)`; `row.detail(Part::Rule(rule))`.
- *Описание правила.* `ui.detail(Part::Rule(id)).title(d!(name)).body(Part::RuleText)` + `ui.text` — у Sonar описания в HTML с примерами кода (G-richtext, здесь терпимо: `mono` для примеров).
- *Quick fix, AI CodeFix.* Правка файла — редактора нет; можно применить патч на диск (`ruff --fix`) через `run` под `.confirm(..)` — терминальный аналог quick fix; годится.
- *Открыть находку.* G-open-file (`$EDITOR +line`).
- *Connected mode.* `cx.net().get(sonarcloud/api/..).bearer(&tok)` — allowlist в манифесте: сервер SonarQube у Enterprise свой (G-net-allow-dynamic, известная).
- *Секреты в коде.* Сканер их найдёт и **напечатает в stdout** — в канал процесса и в панель «Журнал» (G-secret-env, сторона «вывод процесса — секрет»); «известные форматы токенов вырезаются» закроет AWS/GitHub-токены, не всё.
- *Строка состояния.* `ui.status([item("scan").icon(icon::SHIELD).text(m!(findings, count = n)).tone(if crit > 0 { Tone::Danger } else { Tone::Success })])`.
- *Зависание.* LSP молчит — `Lagged`/тишина по таймеру; `ui.notice(Notice::Stale, Tone::Warning, m!(analysis_stale, since = t))`; `run` — `TimedOut` в журнал и `Tone::Dim` у статуса; карточка плагина показывает процесс и кнопку «погасить».

```rust
Event::Watch { event: WatchEvent::Changed { changes, .. }, .. } => {
    let files: Vec<String> = changes.into_iter().filter(|(p, c)| *c != Change::Removed && is_source(p)).map(|(p, _)| p).collect();
    self.pending.extend(files); cx.timer().after(ms(300), Alarm::Scan);            // склеить серию сохранений
}
Event::Timer(Alarm::Scan) => {
    let files = std::mem::take(&mut self.pending);
    cx.process().run(cmd("ruff").args(["check", "--output-format", "json"]).args(&files).cwd(&self.root))
        .timeout(ms(60_000)).label("ruff").tag(Work::Scan).then(move |this, _cx, out| {
            let out = out?;                                                          // exit 1 = «есть находки», не ошибка
            this.findings.retain(|k, _| !files.iter().any(|f| k.starts_with(f)));   // заменить находки этих файлов
            for f in parse(&out.stdout_text())? { this.findings.insert(key(&f), f); }
            if out.truncated { return Err(Error::invalid("report truncated at 1 MiB")) }
            Ok(())
        });
}
```

**Чего не хватает**
- **G-open-file**, **G-richtext** (описания правил), **G-net-allow-dynamic** (свой сервер), **G-secret-env** (находки-секреты в журнале).
- `run` с потолком 1 МиБ на JSON-отчёты: не дыра, но `run(..).stdout(Sink::File(..))` (или `.large()`) стоит добавить.
- Quick fix в редакторе — граница.

**Вердикт: в основном.** Сканер по вотчеру, таблица с фасетами, LSP, JRE — ложатся образцово; переход к строке кода и подсветка правил — то, чего у терминального продукта нет по природе.

---

## Сводная таблица

| # | плагин | вердикт | дыры |
|---|---|---|---|
| 1 | Copilot Chat как панель | частично | G-stream-partial, G-text-patch, G-richtext, G-job-progress, G-read-screen, G-clipboard, G-send-foreign |
| 2 | WakaTime | частично | G-focus, G-activity, G-status-headless |
| 3 | Settings Sync | частично | G-config-files, G-oauth-listener (обойдена device flow) |
| 4 | Live Server | в основном | G-listen, G-status-headless |
| 5 | Markdown Preview Enhanced | частично | G-richtext, G-images |
| 6 | CodeTour | в основном | G-open-file, G-richtext, G-images, G-send-foreign, G-focus |
| 7 | Peacock | нет | G-project-colour (и граница PL10) |
| 8 | Pomodoro | в основном | G-status-headless, G-activity, G-focus, G-sound |
| 9 | Spotify | в основном | G-oauth-listener, G-random, G-status-headless |
| 10 | Slack / Discord | частично | G-websocket, G-oauth-listener, G-random, G-richtext, G-status-headless, G-activity |
| 11 | GitHub Notifications | полностью | G-status-headless (только без панели) |
| 12 | 1Password | в основном | G-secret-env, G-clipboard, G-send-foreign |
| 13 | Version Lens | полностью | G-net-allow-dynamic, G-open-file |
| 14 | Python Environments | в основном | G-session-env-hook |
| 15 | SonarLint-сканер | в основном | G-open-file, G-richtext, G-net-allow-dynamic, G-secret-env |

Итог: полностью 2, в основном 7, частично 5, нет 1.

## Все дыры, по числу задетых плагинов

| дыра | задето | что это | предложение |
|---|---|---|---|
| **G-richtext** | 7 (1, 5, 6, 10, 15, + слабо 12, 13) | нет архетипа для размеченного текста: заголовки, инлайн-ссылки, блоки кода с копированием, таблицы в потоке | архетип `markdown` со `source: file | text | channel`; рендерит хост, снимок несёт источник, а не разметку; изображения — отдельным решением |
| **G-status-headless** | 7 (2, 4, 8, 9, 10, 11, + 1 косвенно) | `status.publish` привязан к `view-id`, а `render` зовётся только для представлений; плагин без панели лишён строки состояния, формы и баннеров — вопреки `design.md` | `cx.status().set(items)` и `cx.notice(..)` как ресурсы плагина, не представления; `HostEvent::RenderRequested` для «плагинного» снимка, либо явно записать: «нет панели — нет статуса» |
| **G-open-file** | 5 (6, 13, 15, + 5, 12) | «показать файл в строке N» — у molf уже есть (`$EDITOR` сессией в панели «Журнал»), плагину не отдано | `cx.shell().open_path(path, line)` / `cx.view(v).open_path(..)`: хост открывает так же, как для журнала |
| **G-oauth-listener** | 3 (3, 9, 10) | принять один редирект на loopback, не показав `code` в журнале | хостовый одноразовый приёмник: `cx.net().callback().then(..)` — слушает хост на эфемерном порту, отдаёт URL и один query; в аудит без значений |
| **G-focus** | 4 (2, 6, 8, + 10) | плагин без панели не знает, какой проект/сессия сейчас у человека | `HostEvent::Focus { window, session, cwd, project }` под отдельным правом `focus:read`; наблюдение фокуса — не «активная сессия как цель» из D40, но спросить владельца |
| **G-activity** | 4 (2, 8, 10, + 9) | «человек что-то делал в сессии X» — без содержимого, склеенно | `HostEvent::Activity { session, at }` не чаще 1/с под правом `activity:read`; решение о приватности — владельцу |
| **G-secret-env** | 3 (12, 15, + 1) | секрет, прочитанный из процесса, идёт в канал журнала и панель; `env` не умеет `Secret`; аудит env не описан | `run(..).stdout(Sink::Secret)` (мимо кольца), `cmd().env_secret(k, &Secret)`, `cx.secrets().mark(&s)` для вырезания |
| **G-send-foreign** | 4 (1, 6, 12, + 14) | `send_text` только в свои сессии; D40/PL27 обещали явный `session-id` любой сессии под правом `sessions:input` | решить расхождение контракта с D40 явно; если «только свои» — записать в журнал решений |
| **G-net-allow-dynamic** | 3 (13, 15, + 3) | статический allowlist хостов в манифесте против реестров/серверов из настроек человека | уже у владельца (`plugins.<id>.allow`) |
| **G-clipboard** | 2 (1, 12) | нет «скопировать текст»; есть только `.copy()` у пары `detail` | `cx.view(v).copy(text)` — эффект окна (F3); в v1 хотя бы `.copy()` на строке `text` и ячейке таблицы |
| **G-stream-partial** | 1 (1) | канал журнала — целые строки; токен без `\n` не виден | канал-поток: `journal().open_stream` с «дописать к последней строке»; проверить, что показывает `log` у процесса с `Framing::Raw` |
| **G-text-patch** | 1 (1) | `text.publish` — полный список строк каждый снимок; потолок 128 КиБ | патч по `key` у `line`, как у строк списка: SDK уже диффит |
| **G-job-progress** | 1 (1) | `job` отдаёт один результат; потоковый HTTP из `job` нечем дострочить | `JobCx::emit(bytes)` → `Event::Job { job, event: Progress(..) }` |
| **G-websocket** | 1 (10) | исходящий WebSocket — граница; sidecar `websocat` работает | ресурс `net.socket(url).frames(JsonLines)` в фазе 2 — та же форма «запрос плюс события», что у `proc`; шов записать сейчас |
| **G-listen** | 1 (4) | входящие соединения в госте — граница | не открывать; задокументировать паттерн sidecar и хостовый одноразовый приёмник (G-oauth-listener) как единственное исключение |
| **G-random** | 2 (9, 10) | нет криптографической случайности: PKCE, `state`, джиттер | `wasi:random/random@0.2.0` в мир — дёшево и закрывает OAuth |
| **G-config-files** | 1 (3) | файлы настроек/раскладки ядра и список плагинов не видны иначе как через `cat` | `dirs = ["config"]` в манифесте с событием изменения, или явный ресурс `config-files` с атомарной записью |
| **G-session-env-hook** | 1 (14) | плагин не влияет на окружение сессий, которые создаёт ядро | `sessions.env_contribution(scope, vars)` с пометкой в сессии; вопрос владельцу — хотим ли влияния на чужие сессии |
| **G-read-screen** | 1 (1) | вывод терминала человека как контекст — граница | оставить границей; в чат-панели это заметная потеря |
| **G-images** | 2 (5, 6) | картинка из файла/URL | поле `image(path)` у `markdown`/`detail` со ссылкой на файл, байты мимо снимка |
| **G-project-colour** | 1 (7) | цвет/имя проекта — ядро (P1–P4), плагину не отдано | сказать «нет» явно: это то, чего должно быть ровно одно |
| **G-sound** | 1 (8) | звука нет | граница; не предлагать |

Три наблюдения поверх списка:

1. **Не-панельный плагин — заявлен, но не обеспечен.** `design.md` обещает статус, уведомление и команды без панели; в контракте `status`, `notices`, `form` привязаны к `view-id`, а снимок спрашивают только у представления. Шесть из пятнадцати расширений — это в первую очередь элемент строки состояния. Это самая дешёвая дыра для закрытия и самая частая.
2. **OAuth — это три маленькие дыры вместе**: приёмник редиректа, случайность для PKCE, и то, что sidecar печатает `code` в канал процесса. По отдельности каждая кажется мелочью; вместе они означают, что ни один плагин к Spotify/Slack/Google без device flow не пишется чисто.
3. **Секреты через процессы.** Дисциплина `Secret` в SDK хороша, пока секрет рождается в `secrets.get`; как только он приходит из `op read`, `aws sts`, вывода сканера — он в кольце канала и в панели «Журнал» до вырезания по «известным форматам». Для терминального продукта, где `op run`/`aws-vault` — норма, это стоит закрыть до заморозки `proc`.
