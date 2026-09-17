# SDK автора

Крейт `molf` для плагина на Rust под `wasm32-wasip2`. Он прячет ящик и цикл,
диффит строки, переводит письма хоста в типизированные события и не даёт
написать самые дорогие ошибки. Здесь форма API; шесть плагинов на нём в
[`examples/`](examples/), контракт под ним в [`protocol.md`](protocol.md).
Форма прошла ревизию по корпусу примеров
([`reports/review-sdk.md`](reports/review-sdk.md)); что из неё выросло,
названо в конце.

## Плагин целиком: три функции

```rust
use molf::prelude::*;

molf::messages!("i18n");            // ключи каталога становятся константами

#[derive(Act)] enum Act { Clear }   // идентификаторы действий: тип, не строка
#[derive(Tag)] enum Alarm { Tick }  // теги таймеров, меток и частей: тоже тип

#[molf::plugin]                     // цикл, ящик, дифф и рукопожатие живут здесь
struct Hello { lines: Vec<String> }

impl Plugin for Hello {
    fn new(cx: &mut Cx<Self>) -> Self {
        cx.timer().every(ms(1000), Alarm::Tick);
        Self { lines: vec![] }
    }

    /// Одно событие, быстро. Долгое запускается, а не делается.
    fn update(&mut self, ev: Event, cx: &mut Cx<Self>) -> Result<()> {
        match ev {
            Event::Timer(Alarm::Tick) => {
                cx.process().run(cmd("date")).then(|this, _cx, out| {
                    this.lines.push(out?.stdout_text());
                    Ok(())
                });
            }
            Event::View { event: ViewEvent::Action { id: Act::Clear, .. }, .. } => self.lines.clear(),
            _ => {}
        }
        Ok(())                       // модель помечена грязной сама, см. правило 4
    }

    /// Чистая функция от состояния. Ни размеров, ни цветов, ни коалесинга.
    fn render(&self, view: &View, ui: &mut Ui) {
        ui.list("main")
            .actions([act(Act::Clear, m!(clear))])
            .rows(self.lines.iter().enumerate().map(|(i, l)| row(i).title(d!(l))));
        ui.root("main");
    }
}
```

Четыре правила, которые SDK делает видимыми, а не документированными:

1. **`update` возвращается быстро.** Через 300 мс без входа в `wait` хост
   вешает значок, через 1 с приглушает панели и перестаёт копить ввод. Сам
   `update` ничего не ждёт: всё, что ждёт, либо `then`, либо `job`, либо
   `call` с дедлайном.
2. **`render` не может позвать эффект**: у `Ui` нет ни процессов, ни сети, ни
   таймеров. Это ошибка типа.
3. **`Result<()>` из `update`**: ошибка уходит в журнал плагина и в баннер
   представления с текстом. Событие, которое никто не разобрал, SDK пишет в
   журнал на уровне `debug`. Прерывание человеком до автора не доходит:
   идущий `call` возвращает `Err(Error::Interrupted)`, и правило «игнорировать
   нельзя» исполняет SDK, а не дисциплина.
4. **Снимок устаревает сам.** `update` и замыкание `then`, вернувшиеся `Ok`,
   помечают модель грязной. `dirty` это флаг, хост спросит снимок не чаще кадра для видимого
   и раз в секунду для скрытого, поэтому лишняя пометка ничего не стоит, а
   забытая стоит окна с устаревшими данными. `cx.clean()` для ветки, которая
   заведомо ничего не меняла; `cx.view(v).dirty()` для того, что видит одно
   окно, и это оптимизация, а не умолчание.

## Карта API: по источнику

Всё, что видит автор, разложено по одному правилу: у каждого источника одно
имя, и оно одно и то же с обеих сторон, у запроса в `cx` и у ответа в
`Event`. Что относится к одному окну, лежит под `View` и в `cx.view(v)`.
Что относится к плагину целиком, под `Host` и плоскими методами `cx`. Что
общее для всех плагинов, отдельным интерфейсом с отдельным правом.

```rust
enum Event {
    /// Про самого плагина, от демона.
    Host(HostEvent),          // Started { resources, cold, last_error }, Config,
                              // Command { id: Act, context, origin }, InputWhileBusy { dropped }
    /// Про одно окно. Всё, что несёт `ViewId`, здесь и только здесь.
    View { view: ViewId, event: ViewEvent },
                              // Opened { context }, Context { context }, Visible(bool), Closed,
                              // Action { part, id: Act, rows }, Submit { part, row, fields },
                              // Selection { part, keys }, Expansion { part, row, open },
                              // Query { part, text }, More { part },
                              // Moved { part, key, before }, Stdin { part, text }
    /// Ответы на то, что плагин попросил. Имя варианта это имя полки в `cx`.
    Timer(Tag),                                                // cx.timer()
    Watch    { watch: WatchId,       event: WatchEvent },      // cx.watch()
    Proc     { proc: Proc,           event: ProcEvent },       // cx.process()
    Download { download: DownloadId, event: DownloadEvent },   // cx.download()
    Session  { session: SessionId,   event: SessionEvent },    // cx.sessions(), только свои
    /// Общее для всех плагинов, по отдельному импорту `agents`.
    Agent(AgentEvent),                                         // cx.agents()
}
```

Ответы на `run`, `net`, `download`, `job` сюда не попадают: они приходят в
замыкание `then` по `seq`. Широковещания нет: каждое письмо адресовано, и
плагин не фильтрует чужое. Единственный общий поток это `Agent`, и он
включается отдельным импортом, который человек видит в карточке плагина.

`cx` по тем же полкам:

| полка | что там | кому адресовано |
|---|---|---|
| `cx.view(v)` | `dirty()`, `reject(part, ..)`, `reveal_session(s)`, `open_path(path, line)`, `notify(tone, msg)`, `commands_enabled(&[Act])`, `notices(..)` | одно окно |
| `cx.origin(o)` | то же, что `cx.view(v)`, кроме `dirty`/`reject`: адресат команды палитры без панели | клиент, нажавший команду |
| `cx.views()` | карта открытых окон и их контекстов | чтение |
| `cx.shell()` | `notify(tone, msg)`, `open_url`, `commands_enabled(&[Act])` | все окна |
| `cx.status(items)`, `cx.notices(list)` | полоса состояния и баннеры плагина, не представления; работают без единой панели | все клиенты |
| `cx.timer()`, `cx.watch(..)`, `cx.process()`, `cx.download()`, `cx.net()`, `cx.job(..)`, `cx.sessions()` | билдеры; ответ в `then` или в `Event` с тем же именем | демон |
| `cx.agents()` | `list()`, `info(s)`, только чтение | все сессии |
| `cx.settings()`, `cx.store()`, `cx.secrets()`, `cx.paths()`, `cx.now()`, `cx.platform()` | чтение без ожидания | сам плагин |
| `cx.journal()`, `cx.series(..)` | каналы и ряды, на которые ссылается `render` | сам плагин |
| `cx.clean()`, `cx.cancel_tag(..)` | цикл и отмена | сам плагин |

Три следствия. Обработчик окна это один `match` по `ViewEvent`, и `view`
уже в руках: `Event::View { view, event } => match event { .. }`. Команда
палитры с контекстом окна приходит как `ViewEvent::Action` с пустыми `rows`,
команда без контекста окна как `HostEvent::Command { id, context, origin }`:
`context` захвачен при нажатии (сессия, cwd, проект по `context = "session"`
манифеста), `origin` — куда отвечать через `cx.origin(o)`. Плагин, который создаёт
сессии, видит только свои через `Event::Session`; наблюдатель всех агентов
импортирует `agents` и получает `Event::Agent`, и это отдельная строка в его
карточке.

## Долгая работа: один билдер, три конца

Запрос к хосту собирается билдером и кончается одним из трёх способов. Форма
кода одна, разная только точка ожидания.

```rust
cx.process().run(cmd("git").args(["rev-parse", "HEAD"])).then(|this, cx, out| …);
cx.process().run(cmd("git").args(["rev-parse", "HEAD"])).call(ms(300))?;
cx.process().run(cmd("git").args(["rev-parse", "HEAD"])).wait()?;   // только в job
```

**`then`** это продолжение: замыкание живёт в SDK и зовётся из цикла, когда
придёт ответ, панель жива всё это время. Замыкание получает `this: &mut Self`
и `cx`, поэтому состояние правится прямо в нём. Отменённый хендл `then` не
зовёт вовсе: «отменили» не приходит как «не получилось».

**`call`** это ответ прямо сейчас, внутри `update`. Дедлайн это аргумент, а не
умолчание; пока вызов идёт, хост показывает человеку «ждёт `git rev-parse`»
и даёт кнопку «прервать», которая превращается в `Err(Error::Interrupted)`.

**`wait`** есть только в `job`: там блокировать и есть смысл.

**`job`** это не способ ждать, а вторая инстанция того же `.wasm`: обычная
блокирующая функция, которой не видно состояния плагина и результат которой
приходит в `then`. Инстанция стоит 135 КБ и 90 мкс, память считается в общий
потолок плагина.

```rust
#[molf::job]
fn fetch_prs(cx: &JobCx, repo: Repo) -> Result<Vec<Pr>> {
    let token = cx.secret("github/token")?;
    let res = cx.http().get(api(&repo)).bearer(&token).retry(3).send()?;   // блокирует
    res.error_for_status()?.json()
}

cx.job(fetch_prs, repo.clone()).tag(Work::Fetch).then(|this, cx, prs| {
    this.pages.insert(repo, prs?);
    Ok(())
});
```

В `job` есть `cx.sleep(span)`, `cx.now()`, `cx.http()`, `cx.process().run(..).wait()`,
`cx.secret(key)`, файлы через `std::fs`. Чего нет нигде: `async fn`, `block_on`,
своего цикла, `std::thread`. Потоков у гостя нет, а всё, для чего они нужны,
покрывают три конца и `job`.

## Идентификаторы типами, а не строками

Метка процесса, тег таймера, идентификатор части, ключ `once` и идентификатор
действия это пространства имён. Собирать их `format!` и разбирать
`strip_prefix` не нужно: SDK кодирует перечисление в строку контракта и
обратно.

```rust
#[derive(Tag)] enum Res { Lsp(Worktree), Events, Logs(ContainerId) }
#[derive(Tag)] enum Alarm { Linger(Worktree), Redial(Worktree), Poll }
#[derive(Act)] enum Act { Open, Restart, Cancel, Remove }

cx.process().spawn(..).tag(Res::Lsp(wt.clone())).start()?;
cx.timer().after(ms(60_000), Alarm::Linger(wt.clone()));
…
Event::Timer(Alarm::Linger(wt)) if !cx.views().any_on(&wt) => …
Event::View { view, event: ViewEvent::Action { id: Act::Restart, .. } } => …
```

`match` становится исчерпаемым, опечатка не компилируется, а `act(Act::Restart,
m!(restart))` и ветка обработчика перестают быть двумя строками, которые
однажды разойдутся. Команды манифеста с тем же `id` приходят как
`ViewEvent::Action { rows: [] }`: палитра и панель это одно намерение.

## Процессы

```rust
let ra = cx.process()
    .spawn(cmd(&bin).args(["--stdio"]).cwd(&wt).env("RA_LOG", "error"))
    .stdin()                                   // труба к stdin
    .stdout(Framing::ContentLength)            // кадры плагину, дренаж и журнал у хоста
    .stderr(Sink::Journal)                     // только в журнал
    .group()                                   // своя группа: SIGTERM дойдёт до детей
    .tag(Res::Lsp(wt.clone()))                 // один на worktree, переживает поколение
    .on_adopt(OnAdopt::Restart)                // протокол с состоянием: честный перезапуск
    .label("rust-analyzer")
    .start()?;                                 // Started { proc, adopted, restarted }

if !ra.adopted || ra.restarted {               // новый или перезапущенный: рукопожатие заново
    ra.write(&rpc::request(1, "initialize", init(&wt)))?;   // Content-Length ставит SDK
}
```

**Метка занята значит ресурс нашёлся.** Если метку держит наше прошлое
поколение или соседнее окно, `start` возвращает тот самый живой процесс с
`adopted == true`. Ошибки здесь нет: дедупликация «два окна, один сервер»
живёт у хоста.

`Framing: Into<Sink>`, поэтому `.stdout(Framing::Lines)` и `.stdout(Sink::Journal)`
это один метод. `.output(sink)` ставит оба потока в один приёмник; два
`Sink::File` на один путь запрещены. `Sink::File(path).cap(mb(5))` режет файл
у хоста. `.ring(n)` задаёт кольцо канала процесса. `.overflow(Stall |
DropOldest)`; умолчание зависит от обрамления.

События несут хендл, а не идентификатор: `Event::Proc { proc, event }` с
`ProcEvent::Frame(frame)`, `Exited(exit)`, `Writable`, `Lagged { stderr,
dropped }`. `proc.tag()` возвращает `Option<Res>`, так что
«это мой сервер?» это `match proc.tag()`.

`exit.outcome()` и `completion.outcome()` дают один вердикт: `Outcome::Ok`,
`Failed(code)`, `Cancelled`, `TimedOut`. `cancelled` считает хост: процесс,
убитый своим же сигналом, не станет `failed`. `completion.check()?`
превращает неудачу в `Err`, чтобы она уехала в журнал и баннер по правилу 3.

`proc.signal(Signal::Term)?` возвращает `Ok(false)`, если процесса уже нет:
гасить мёртвое не ошибка. `cx.process().by_tag(Res::Events)`,
`signal_by_tag(tag, sig)`, `proc.channel()` для `ui.log()`.

Разовая команда: `cx.process().run(cmd("git").args(["merge", &br]).cwd(&wt))
.once(Once::Merge(pr)).timeout(ms(30_000)).then(..)`. `once` это ключ
идемпотентности: после паники посреди дела новое поколение спросит
`cx.process().lookup_once(key)` и получит записанный итог, а не запустит
второй раз.

## Ресурсы: таймеры, вотчер, скачивание, сессии, сеть

```rust
cx.timer().after(ms(60_000), Alarm::Linger(wt));         // → Event::Timer(Alarm::Linger(wt))
cx.timer().every(ms(3_000), Alarm::Poll);                // тики схлопываются; тот же тег заменяет таймер
cx.timer().cancel(Alarm::Poll);

let w = cx.watch(&wt).include(["**/*.rs"]).debounce(ms(300)).start()?;
// → Event::Watch { watch, event: WatchEvent::Changed { changes, dropped } }

cx.download().url(&url).to(cx.paths().data.join("ra")).unpack(Unpack::Gzip)
    .sha256(&sum).executable().tag(Res::Download)
    .on_progress(|this, _cx, p| this.progress = Some(p))
    .then(|this, cx, done| { this.binary = Some(done?.path); this.start_server(cx) });
// хендл: DownloadId, cx.download().cancel(id)

let s = cx.sessions().create(cmd("claude").cwd(&dir))
    .tag("swarm", &task.id).reuse()              // живая сессия с меткой вернётся сама
    .start()?;
cx.sessions().send_text(s, &prompt).submit()?;
cx.sessions().send_signal(s, Signal::Int)?;
cx.sessions().close(s).force()?;
cx.sessions().list()                             // только свои; все сессии у cx.agents().list()
let tail = cx.sessions().tail_channel(s, 20)?;   // канал журнала для ui.log()
// → Event::Session { session, event: SessionEvent::Agent { state, source } }: только свои
cx.agents().list(); cx.agents().info(s)?;      // все сессии, отдельный импорт `agents`
// → Event::Agent(AgentEvent::State { session, state, source })

cx.net().post(url).bearer(&token).json(&body)?.timeout(ms(10_000)).retry(3).then(..);
```

`.retry(n)` это экспонента с джиттером; джиттеру нужна энтропия, которой у
гостя нет. `Backoff::exponential(min, max).max_tries(5)` с `next() -> Option<Span>`
и `reset()`: политика в SDK, как обещано.

**Хендлы владеют ресурсом внутри поколения.** `WatchId`, `Series` и
`DownloadId` гасят ресурс на `Drop`; `.keep()` оставляет его жить. `Channel`
это `Copy`-идентификатор кольца у хоста, не хендл: канал процесса живёт с
процессом, канал из `journal().open` с поколением. Таймеры не хендлы, а
теги: `cx.timer().after`/`.every` возвращают `()`, отмена по тегу, тот же тег
заменяет прежний таймер.
Метка остаётся тем, чем была: обещанием пережить поколение. Всё, что взяло
`.tag()`, приходит новому поколению в `HostEvent::Started { resources, cold, .. }`
с состоянием `alive | restarted | killed | lost`; плагин не усыновляет вручную,
хост уже сделал объявленное.

`cx.cancel_tag(Work::Fetch)` отменяет всё висящее с этой меткой: «закрыли
последнюю панель, снять все запросы» без ручного списка хендлов.

## Представления и состояние

Карту открытых представлений держит хост, переписывать её себе не нужно:

```rust
cx.views().get(view)          // Option<&Context>: проект, worktree, cwd, сессия, репозиторий
cx.views().any_visible()      // фон работает, только пока на него смотрят
cx.views().any_on(&wt)        // кто-нибудь ещё смотрит на этот worktree
cx.views().is_empty()         // последняя панель ушла
for (id, ctx) in cx.views() { … }
```

В `render` контекст своего представления у `view`: `view.context().worktree()`.
Выбор строк тоже состояние хоста: `view.selection("boxes")`. Подписка
`Notify::SELECTION` нужна лишь когда от выбора зависит работа вне `render`:
процесс, запрос, таймер.

События представления приходят под `Event::View { view, event }`, и
`ViewId` нигде больше не встречается: `ViewEvent::Opened { context }`,
`Context { context }`, `Visible(bool)`, `Closed`, `Selection { part, keys }`,
`Expansion { part, row, open }`, `Submit { part, row, fields }`, `Stdin { part, text }`,
`Moved { part, key, before }`, `Action { part, id, rows }`. `rows` всегда
содержит строку под курсором, когда выделения нет; команда манифеста с
контекстом окна приходит с пустым `rows`, команда без контекста как
`HostEvent::Command(Act)`.
Ввод несёт `age_ms` и `context_revision`: после заморозки видно, что событию
12 секунд и контекст сменился.

**Состояние на диске.** Каталог состояния плагина это хранилище документов:

```rust
let told: BTreeMap<String, Told> = cx.store().get("told")?;   // пусто, если файла нет
cx.store().set("told", &self.told)?;                          // tmp, fsync, rename, fsync каталога
```

Писать `std::fs::write` поверх живого файла нельзя: оборванная запись это не
«слегка устаревшее состояние», а потерянная связь с тем, что ещё живо.
Настройки: `#[derive(Settings)] struct Cfg { .. }` из `plugins.<id>.*`,
`self.cfg = cx.settings()` (тип выводится из поля), событие `HostEvent::Config`.

## Интерфейс

`render` описывает части. Строки диффятся по ключу в SDK, на провод идут
патчи; потоки не идут вовсе. `render` это полное переобъявление: часть,
которой в этом снимке нет, SDK снимает сам. Порядок объявления не важен,
ссылки разрешаются на `commit`; ссылка на неопубликованную часть и две строки
с одним ключом это ошибка `render`, в журнал и в баннер, а не молча.

```rust
fn render(&self, view: &View, ui: &mut Ui) {
    let picked = view.selection("boxes");                    // выбор хранит хост, per-view
    ui.table("boxes")
        .columns([col("name", m!(col_name)), col("state", m!(col_state)).chip(),
                  col("mem", m!(col_mem)).bytes(), col("up", m!(col_up)).moment()])
        .sort("name", Asc).search().select(Select::Multi).notify(Notify::SELECTION)
        .facet("state", m!(f_state), STATES)
        .actions([act(Act::Start, m!(start)).at(ROW),
                  act(Act::Remove, m!(remove)).danger().confirm(m!(remove_q)).at(ROW),
                  act(Act::Shell, m!(shell)).key("enter").at(ROW),
                  act(Act::Web, m!(open_web)).link(|r: &Row| r.url.clone()).at(ROW)])
        .empty(m!(no_containers))
        .rows(self.boxes.values().map(|c| row(&c.id)
            .cells([text(d!(&c.name)), text(c.state.label()).tone(c.state.tone()),
                    bytes(c.mem), moment(c.created)])
            .facet("state", c.state.as_str())));

    ui.log("logs").channel(self.logs[&picked[0]]).follow().search();   // кольцо у хоста
    ui.chart("cpu").line().series(picked.iter().map(|id| self.cpu[id].id()));
    ui.tabs("root", [tab("boxes", m!(t_boxes)), tab("logs", m!(t_logs)), tab("cpu", m!(t_cpu))]);
    ui.root("root");
}
```

**Строки.** `m!(key, count = n)` это ключ каталога плагина с аргументами,
переводит хост; `d!(s)` это данные без перевода; `label()` у состояния
объявлен рядом со значением, подпись никогда не выводится из идентификатора.
Опечатка в ключе не компилируется: `molf::messages!("i18n")` делает ключи
константами. Время и числа едут числами: `moment(t)`, `span(d)`, `bytes(n)`;
«3 минуты назад» и склонение у хоста, поэтому один `render` на все окна и
языки. В баннер момент тоже уходит аргументом: `m!(offline_since, since = t)`.

**Действия** объявляются один раз на часть, строки ссылаются по `Act`.
`.at(PART | ROW | EMPTY)`, умолчание `PART`: кнопка на строке это осознанное
`.at(ROW)`. `.on(bool)` даёт переключатель, `.confirm(msg)` двухшаговое
подтверждение у хоста (событие приходит только после второго нажатия),
`.form(part)` открывает форму, `.link(..)` открывает URL без круга в гостя,
`.enabled(bool)`, `.danger()`, `.key("enter")`. Кнопка баннера и полосы
состояния это тоже запись: `ui.notice("engine", Tone::Error, m!(engine_down))
.body(d!(err)).action(act(Act::Retry, m!(retry)))`, у кнопки есть подпись и
ключ.

**Строки и части.** `row(key).parent(p).lazy().title(l).subtitle(l).chips([..])
.icon(i).tone(t).moment(t).facet(k, v).actions([..]).detail(part)`; `parent`,
`subtitle`, `detail` принимают `Into<Option<_>>`, близнецов `*_opt` нет. Дерево
это `parent` и `lazy`, раскрытие хранит хост, `ViewEvent::Expansion` приходит, когда
строка обещала детей. `tab(part, title).count(n).closable()`. `ui.detail(part)
.title(l).subtitle(l).pair(k, v).body(part).actions([..])`, `.copy()` у пары.
`ui.split(part, Axis::Column).parts([("a", 0.35), ("b", 0.65)])`.
`ui.text(part).lines(..)` с `line().indent(1).strong(l).dim(l).mono(l)`: люк,
панель из него помечена в карточке плагина как raw text. `ui.status([status::item(id)
.icon(i).text(m).tone(t).action(act(..))])`.

**Лог и график.** `ui.log(part).channel(ch)` или `.from_file(path).tail(n)`,
`.follow().search().wrap().input(field).actions([..])`. Строки в снимок не
попадают: `ui.log()` принимает только канал или файл. `cx.series(title, unit,
window, points) -> Series` с `id()`, `push(moment, value)`, `clear()`; окно
объявлено у серии, у части только `.line() | .area() | .bars()`.

**Формы.** `ui.form(part, [field::line("title", m!(f_title)).required(),
field::multiline("prompt", m!(f_prompt), 8), field::secret("token", m!(f_token)),
field::number("limit", m!(f_limit)).range(1.0, 64.0).int(),
field::toggle("watch", m!(f_watch)).value(self.watching),
field::select("agent", m!(f_agent), AGENTS), field::path("root", m!(f_root)).dir(),
field::span("every", m!(f_every))]).title(m).submit(m).cancel(m)`. Событие
`ViewEvent::Submit { part, row, fields }`: `fields.get("title") -> &str` (хост уже
проверил `required`), `fields.opt("note")`, `fields.flag("watch")`,
`fields.num("limit")`. Ошибка, которую хост не проверит сам: `cx.view(view).reject(part,
[("branch", m!(no_such_branch))])?`, черновик сохраняется. Поле `secret` в
снимок не попадает никогда.

## Журнал и секреты

```rust
log::info!(target: "poll", "fetched {n} PRs");           // крейт log, уровень с хоста
println!("debug: {:?}", x);                              // тоже в канал плагина
let ch = cx.journal().open("stats", 2000)?;              // свой канал под ui.log()
cx.journal().write(ch, Level::Info, "ok");

let t: Secret = cx.secrets().get("github/token")?.ok_or(Error::NoToken)?;
format!("{t:?}")  == "Secret(***)";                      // Debug и Display замаскированы
req.bearer(&t)                                           // единственный потребитель
cx.secrets().set("github/token", &value)?;               // из поля secret формы, один раз
```

## Проверка без окна

```rust
#[test]
fn stuck_after_ten_minutes() {
    let mut h = Harness::<Swarm>::new();
    let view = h.start();                                  // HostEvent::Started + ViewEvent::Opened
    h.event(Event::Agent(AgentEvent::State { session: sid, state: AgentState::Waiting, source: AgentSource::Hooks }));
    h.advance(mins(10));                                   // таймеры срабатывают
    assert!(h.render(view).list("queue").row("t1").has_tone(Tone::Warning));
    assert_eq!(h.notices().len(), 1);
}
```

Гарнитура: `Harness::new()`, `start()`, `start_with([live(tag, Adopted::Restarted)])`,
`event(ev)`, `advance(span)`, `complete(label, Completion::ok(stdout))` для
висящих `then`, `frame(tag, bytes)`, `submit(view, part, fields)`, `rejects()`,
`secrets()`, `processes()`, `process(tag).argv` и `.stdin_text()`,
`render(view)` со структурным снимком, `notices()`. Она крутит цикл сама;
`molf plugin render fixture.json` печатает панель текстом.

## Что SDK запрещает или делает сам

| ошибка автора | что происходит |
|---|---|
| `await`, `block_on`, `std::thread` | не компилируется: их нет в мире плагина |
| эффект внутри `render` | не компилируется: у `Ui` нет `Cx` |
| `call` без дедлайна | не компилируется: аргумент обязателен |
| опечатка в `Act`, теге или ключе каталога | не компилируется: это тип, а не строка |
| забытый `dirty` | такой ошибки нет: `update` метит модель сам |
| две строки с одним ключом, ссылка на часть, которой нет | ошибка `render` в журнал и баннер |
| секрет в `format!` | печатается `Secret(***)` |
| два окна, один worktree, два `spawn` с одной меткой | `Started { adopted: true }`, дублей нет |
| сигнал процессу, которого уже нет | `Ok(false)` |
| отменённый по метке хендл | `then` не зовётся вовсе |
| повторный `every` с тем же тегом | заменяет прежний таймер |
| забытая остановка вотчера или серии | такой ошибки нет: хендл гасит ресурс на `Drop` |
| прерывание человеком не разобрано | такой ошибки нет: `call` возвращает `Err(Interrupted)` |
| хендл `then` без замыкания | предупреждение `#[must_use]`; результат уйдёт в журнал |
| строки лога в снимке | нет такого узла: `ui.log()` принимает только канал или файл |
| `std::fs::write` поверх состояния | `cx.store()` пишет атомарно; прямая запись это выбор автора |

## Что выросло из примеров и ревизии

Шесть плагинов в [`examples/`](examples/) написаны по этому документу тремя
авторами, а критик прочитал их как один корпус
([`reports/review-sdk.md`](reports/review-sdk.md)). Что изменилось в форме:

- **`dirty` по умолчанию.** Два автора независимо поставили безусловный
  `dirty_all` в конец `update`, третий трижды забыл его в витрине. Умолчание
  перевёрнуто.
- **Один билдер, три конца.** `cx.call(cx.process().run(..), ms)` брал `cx`
  дважды и не компилировался бы; дедлайн переехал на билдер.
- **`Started { proc, adopted }`.** Три автора из трёх ловили `Err(TagTaken)` и
  извинялись в комментарии, что это не ошибка. Неправ был API.
- **Идентификаторы типами.** Двенадцать `strip_prefix` и один срез по байтам в
  корпусе, шесть `_ => {}`, съедающих опечатку в `id`.
- **`cx.views()`, `cx.store()`, `Outcome`, RAII на хендлах.** Пять плагинов из
  шести держали свою карту представлений, три писали свой `write_atomic`,
  четыре свой `fn is(..)`, три свой вердикт по коду выхода; одна утечка
  вотчера и одна забытая отмена таймера.
- **Кнопка баннера это запись действия.** Двое из трёх оставили кнопку без
  подписи и ключа, третий объявил её действием списка и получил на каждой
  строке.
- **Убраны близнецы `*_opt`, колонка `.state()` стала `.chip()`, `Exit` и
  `Completion` делят `Outcome`, `submit.form` и `action.row` ушли как дубли,
  окно графика объявляется только у серии.**
- **Из контракта вырезано** то, чего не тронула ни одна из пяти намеренно
  тяжёлых задач: живые формы, события фильтра, сортировки, вкладки и окна
  прокрутки, `reveal-view`, прогресс в ячейке, `replay-frames`, заголовки у
  скачивания, `delete` и `list-keys` у секретов и ещё десяток полей.

Две найденные дыры вынесены владельцу: `net` в манифесте статический, а хост
для Enterprise живёт в настройках, нужен ключ `plugins.<id>.allow`; раздел
`[capabilities]` манифеста дублирует список импортов компонента и разошёлся с
ним у трёх авторов из трёх, честнее оставить в манифесте только то, чего в
импортах не видно: `programs`, `net`, `dirs`.

Три места, которые нельзя выяснить без компилятора и которые надо проверить
крошечным спайком на настоящем `wit-bindgen` до объявления формы: замыкания
`then` со ссылкой `this: &mut Self` при `'static`, снятие частей, которых нет
в снимке, и дерайв `Tag` через строку контракта.

## Уточнения после правки примеров

Три агента приводили шесть плагинов к этой редакции и назвали, чего в ней
не хватило или что в ней спорило само с собой. Закрыто здесь.

- **`cx.shell()`** для всех окон: `notify(tone, msg)`, `open_url`,
  `commands_enabled(&[Act])`. Адресное одному окну под **`cx.view(v)`**:
  `notify`, `reveal_session(s)`, `commands_enabled(&[Act])`, `reject`, `dirty`.
- **Имена типов**, которыми пользуются события: `Frame` (`bytes()`), `Exit`
  (`outcome()`, `reason`), `Completion` (`id`, `outcome()`, `check()`,
  `stdout_text()`, `stderr_text()`), `Fields`, `Progress { done, total }`,
  `Context` с аксессорами `project_root()`, `worktree()`, `cwd()`,
  `session()`, `repo()`, `LiveResource` с `tag() -> Option<T>` и `state`.
  `Outcome::Failed(Option<i32>)`. `Moment` и `Span` это `Copy`, `PartialEq`,
  `Serialize`, с арифметикой `Moment - Moment -> Span`, `Span::as_millis()`.
- **`Proc::id()`** это идентификатор запуска, печатаемый; им ключуются части,
  вкладки и строки истории, свой счётчик не нужен. `Sink::File(path)`
  принимает шаблон с `{id}`, который хост подставит: имя файла может
  зависеть от идентификатора, выданного после старта.
- **`HostEvent::Started { resources }`** перечисляет процессы, скачивания и
  вотчеры с метками. Сессии там нет: они находятся через
  `cx.sessions().list()` и `info.tag(key)`, потому что метка сессии это
  пара ключ-значение, а не `Tag`.
- **`molf::fs::write_atomic(path, bytes)`** для файлов вне каталога
  состояния (`tasks.yaml` проекта, отчёт): та же дисциплина, что у
  `cx.store()`, но по пути.
- **Баннер**: `ui.notice(id, tone, title).body(label).progress(done, total)
  .action(act(..)).dismissible()`; идентификатор баннера тоже `Tag`.
  `tab(part, title)` принимает `Label`: вкладка запуска называется данными.
- **Сеть**: `cx.net().get(url)`, `.post`, `.put`, `.header(k, v)`,
  `.bearer(&secret)`, `.json(&v)?`, `.timeout`, `.retry(n)`; ответ
  `status()`, `header(name)`, `text()`, `json()`, `error_for_status()`.
- **`molf::jsonrpc`**: `request(id, method, params)`, `notify(method,
  params)`, `parse(bytes) -> Message::{Request, Response { id, .. },
  Notification { method, params }}`. Только конверт.
- **Словарь значков** `icon::*` закрытый и живёт у хоста; чужое имя
  рисуется без значка. `cx.platform()` с `os`, `arch`, `triple()`.
- **`WatchId: PartialEq`**, `Event::Watch { watch, event: WatchEvent::Changed { changes, dropped } }`.
- **`cx.view(v).reject(part, errors)` принимает `Part`**, как и `ui.form(part, ..)`.

## Уточнения после спайка

`spike/sdkspike/` собрал эту форму на настоящем `wit-bindgen` и прогнал
гит-панель через 51 проверку (`measurements.md` §10). Три поправки.

- **Прелюдия экспортирует дерайвы, не трейты.** `#[derive(Act)] enum Act`
  и трейт `Act` в одном пространстве имён не живут; маркерные трейты лежат
  в `molf::marker`, автор их не называет.
- **Событие типизировано плагином.** `impl Plugin` объявляет `type Act`,
  `type Timer`, `type Part`; `#[molf::plugin]` заводит алиасы `Event` и
  `ViewEvent` для этого плагина, поэтому `fn update(&mut self, ev: Event, ..)`
  пишется как здесь. Плагину с несколькими перечислениями тегов (`Res`,
  `Alarm`, `Work`) нужен ассоциированный тип на каждый источник, а не один
  `Tag`: `Event::Timer(Alarm::..)` и `proc.tag() -> Option<Res>` это разные
  типы, и это правильно.
- **`Err` из `update` не отменяет снимок.** Баннер с ошибкой меняет окно,
  состояние могло измениться наполовину: `dirty` уходит и после `Err`.
  `cx.clean()` и `reject` его гасят, как и раньше.

## Уточнения после сорока двух плагинов

Разбор 42 чужих плагинов ([`reports/coverage-30.md`](reports/coverage-30.md))
показал шесть пробелов оболочки ценой в одну функцию каждый и несколько
мелочей. Внесено в контракт и сюда; решения по спорным местам — в
[`reports/decision-coverage.md`](reports/decision-coverage.md).

- **Открыть файл на строке.** `cx.view(v).open_path(path, line)` и
  `cx.origin(o).open_path(..)`: хост открывает тем, чем открывает сам molf
  (`$EDITOR` сессией с `reuse`); плагин о редакторе не знает и `vim +N` в
  сессию больше не печатает.
- **Команда без панели знает контекст.** `HostEvent::Command { id, context:
  Option<Context>, origin }`; `cx.origin(origin).reveal_session(s)`,
  `.send_text(..)` через сессию из `context.session()`, `.notify(..)`.
  «Активной сессии» как цели по-прежнему нет: цель названа в письме.
- **Статус и баннеры без панели.** `cx.status([status::item(..)])` и
  `cx.notices([notice(..)])` принадлежат плагину и видны в каждом клиенте;
  `ui.status(..)` и `ui.notice(..)` в `render` остаются для того, что
  относится к одному окну. Плагин-наблюдатель на двадцать строк без
  `render` теперь честно имеет строку состояния.
- **Скопировать.** `act(Act::Copy, m!(copy)).copy(text)` на части и
  `.copy(|r: &Row| r.url.clone()).at(ROW)` на строке, как `link`: без круга
  в гостя. Чтение буфера обмена не даётся.
- **Секрет через процесс.** `cmd("psql").env_secret("PGPASSWORD", &token)`,
  `.arg_secret(&token)`: значение подставляет хост при `exec`, в аудите
  `<secret:key>`. `cx.process().run(cmd("op").args(["read", ref])).sensitive()`:
  вывод приходит плагину, в журнал идёт `<redacted N bytes>`; дальше
  `cx.secrets().set(key, &value)`.
- **Случайность.** `molf::random::bytes(n)`, `nonce()`, `pkce()` поверх
  `wasi:random`; `Backoff` джиттер теперь настоящий.
- **Сессии.** `info.pid` (DAP `runInTerminal`), `info.foreground`,
  `cx.sessions().rename(s, name)`; `Signal::Stop`, `Signal::Cont`.
- **Запрос-ответ по трубе.** `proc.request(msg).timeout(ms).then(|this, cx,
  reply| ..)`: SDK держит карту `id → замыкание` и таймер, LSP, DAP и MCP
  свою больше не пишут; `proc.notify(msg)` без ответа. Обрамление
  `Framing::JsonDocs` для многострочных документов подряд.
- **Живой запрос и окно строк.** `ui.list(..).search(Search::Ask)` →
  `ViewEvent::Query { part, text }` (дебаунс 150 мс у хоста, только
  последний; часть показывает «ищу» до следующего `commit`), для пикеров и
  поиска за пределами присланного. `.notify(Notify::MORE)` →
  `ViewEvent::More { part }`, когда человек дошёл до конца окна строк:
  потолок 10 000 становится окном. `ViewEvent::Expansion { part, row, open }`
  вместо `Expand`: схлопывание тоже приходит, вотчи на схлопнутых узлах
  гасятся. Сортировка у плагина и превью по курсору — фаза 2.
- **Колонка `percent`**, `field::multiselect`; живой формы нет, ошибка после
  отправки через `reject`; `dirs = ["home:.ssh"]` в манифесте (каталоги
  настроек ядра плагину не даются); `cx.net()` умеет `patch`/`delete`.
- **Опрос — один долгий процесс**, не `run` по таймеру: `spawn(cmd("sh").args(["-c",
  "while :; do ps ...; sleep 1; done"])).stdout(Framing::Lines)` или
  программа с собственным циклом (`docker stats`, `top -b`). Бюджет `run` —
  60 в минуту со всплеском 20, и каждый запуск — строка аудита; опрос раз в
  секунду через `run` это шестьдесят строк в минуту, а не работа.
- **Что записано словами.** `run` возвращает тело до потолка, сверх — `spawn`
  с `Sink::File`. Черновик хоста сильнее `field.value` из `render`, пока
  форма не отправлена или не сброшена `.reset()`. `cx.now()` — стенные
  часы, таймеры монотонные. `open_url` — только `http`, `https`, `mailto`.
  Поток токенов без `\n`: `ui.log().channel(..)` на процессе с
  `Framing::Raw` дописывает последнюю строку, проверить приёмкой.
