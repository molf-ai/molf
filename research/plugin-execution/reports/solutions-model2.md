# Пять плагинов на Модели 2 («гость со своим event loop»)

Отчёт автора плагинов, которому дали Модель 2 и сказали решить пять задач из
`tasks.md`. Пишу как инженер, который это будет писать руками: считаю буферы,
задачи, байты в секунду; где модель бьёт — показываю, где невозможно — говорю.

**Что проверено, а что нет.** Числа про `wasmtime`/`wasi:http`/крейты я НЕ
перемерял в этой сессии. Опираюсь на: `research/plugin-api/measurements.md`
(TLS в госте — стена на C-тулчейне; `reqwest` под wasip2 собирается в
браузерный бэкенд с `__wbindgen`; крейты поверх `wasi:http` — `waki`, `wstd` —
**«не трогались»**, прямая цитата из файла) и на условия `models.md`. Всё, что
дальше помечено «**не проверял**», — предмет для спайка, не для веры.
Арифметика по буферам и трафику помечена «арифметика, не замер».

---

## 0. Общая часть: как вообще устроен плагин в Модели 2

### 0.1. Что такое «свой event loop» на пальцах

Хост один раз зовёт у плагина функцию `run()` и больше от него ничего не
требует. `run()` не возвращается никогда — внутри крутится бесконечный цикл:

1. плагин собирает список всего, чего он сейчас ждёт («пришло ли событие от
   интерфейса», «пришёл ли байт из процесса», «истёк ли таймер», «ответил ли
   сервер»), — в WASI такая «ждалка» называется `pollable`;
2. отдаёт весь список хосту одним вызовом `poll` и **засыпает**;
3. хост будит гостя, когда что-то из списка готово, и говорит, что именно;
4. плагин доделывает соответствующий кусок работы и возвращается в пункт 1.

Всё, что автор пишет как `async` + `await`, — это способ не писать эту машину
руками. Крейт `wstd` (Bytecode Alliance, `wstd::runtime::block_on`) как раз и
есть такой реактор поверх `wasi:io/poll`. SDK molf оборачивает его: автор
видит `cx.spawn(async { … })`, а цикл спрятан.

Ключевое следствие, из которого растут все пять задач: **между вызовами
плагин жив**. У него есть память, в памяти висят процессы, соединения,
таймеры. Это ровно то, чего хотел владелец («не хочу, чтобы плагин был мёртв
между вызовами»).

Второе следствие, из которого растут все проблемы: **поток один и он
кооперативный**. Пока одна задача не дошла до `await`, ни одна другая не
двинется. Не «медленно» — **вообще**. Синхронное чтение файла, разбор 5 МБ
YAML, сериализация снимка — это стоп всему плагину во всех окнах.

### 0.2. Три времени жизни состояния — главная дисциплина модели

Пока плагин был «мёртв между вызовами», вопроса не было. Теперь автор обязан
для каждого куска состояния ответить, что с ним при трёх событиях:

| Слой | Где живёт | Переживает reconnect окна | Переживает перезапуск плагина (новый код / сторож / 3 падения) | Переживает перезапуск демона |
|---|---|---|---|---|
| **durable** | файлы в папке данных (WASI preopen) | да | **да** | **да** |
| **live** | память гостя, живёт с `run()` | да | **нет** | нет |
| **per-view** | память гостя, ключ = `view-id` | да, если `view-id` стабилен | нет | нет |

Правило, которое я применяю во всех пяти задачах: **в `live` лежит только то,
что можно заново вывести** — из `durable`, с диска, из хоста (`sessions.list`),
или у внешнего мира (сервер LSP сам пересчитает диагностики). Всё, чего заново
не добыть (очередь задач, токен, история запусков, «что я уже показывал в
уведомлении»), пишется на диск **в момент изменения**, атомарно (`.tmp` +
`rename`).

Про reconnect есть неочевидная обязанность **хоста**, которую создаёт именно
эта модель. Хост больше не зовёт `render` — снимок толкает гость. Значит,
после reconnect окна хосту неоткуда взять картинку, кроме как:
- (а) попросить гостя — но гость может быть занят или вообще завис, и тогда
  переподключённое окно увидит пустоту;
- (б) **хост сам кэширует последний опубликованный снимок на каждое
  представление и перерисовывает его без участия гостя**.

Правильный ответ — (б), и это надо записать как обязанность хоста. Побочный
приятный эффект: пока гость завис, панель показывает последнюю живую картинку,
а не серый прямоугольник. Побочный неприятный: **панель выглядит живой, будучи
мёртвой** — см. 0.5.

### 0.3. Цикл, который прячет SDK

```rust
// molf-sdk: то, что автор плагина не пишет никогда.
// Крейты: wstd (реактор поверх wasi:io/poll), futures (FuturesUnordered,
// select_biased!, channel), async-channel (очереди между задачами).

pub fn run<P: Plugin>(make: impl FnOnce(&Cx) -> P) -> ! {
    wstd::runtime::block_on(async move {
        let cx = Cx::new();
        let app = Rc::new(RefCell::new(make(&cx)));
        cx.install(app.clone());

        let mut events = cx.host_events();          // input-stream от хоста
        let mut frame  = cx.interval(Duration::from_millis(16));

        loop {
            futures::select_biased! {
                // 1. события интерфейса/конфига/сессий — приоритет выше всего,
                //    иначе клик человека простаивает за спиной потока логов
                ev = events.next().fuse() => {
                    let Some(ev) = ev else { cx.fatal("host event stream closed") };
                    cx.with(|app| app.on_event(ev, &cx));   // короткий вызов, без await
                }
                // 2. завершившиеся фоновые задачи — только чтобы убрать за ними
                _ = cx.tasks().select_next_some() => {}
                // 3. кадр: публикуем то, что испачкали
                _ = frame.next().fuse() => { cx.flush_dirty(&app); }
            }
        }
    })
}

// `cx.with` — ЕДИНСТВЕННЫЙ способ потрогать модель. Он берёт RefCell на
// время замыкания, замыкание не может быть async (нет .await внутри), и
// на выходе помечает представления грязными. Из-за этого невозможно
// написать «взял borrow_mut и ушёл в await» — главную ошибку этой модели.
impl Cx {
    pub fn with<R>(&self, f: impl FnOnce(&mut Model) -> R) -> R { … }

    // Хендл. #[must_use]: `cx.spawn(async {…});` без присваивания —
    // немедленная отмена. Для «пусть живёт само» есть spawn_detached,
    // который кладёт задачу в рантайм-владение и требует явного ключа.
    #[must_use = "дроп хендла отменяет задачу"]
    pub fn spawn<T>(&self, f: impl Future<Output = T> + 'static) -> Task<T> { … }
    pub fn spawn_detached(&self, key: &'static str, f: impl Future<Output=()> + 'static) { … }

    pub fn yield_now(&self) -> impl Future<Output = ()> { … }  // вернуться в poll
}

// Публикация с коалесингом: за кадр — не больше одного снимка на
// представление, и только для видимых представлений.
fn flush_dirty(&self, app: &Rc<RefCell<Model>>) {
    for view in self.dirty.take() {
        if !self.visible(view) { continue; }        // скрытая вкладка не рисуется
        let snap = app.borrow().render(view);       // чистая функция, без await
        self.ui_publish(view, snap);
    }
}
```

Обратите внимание на три места, каждое из которых — реальная ловушка, которую
я видел в async-Rust и которая здесь стоит дорого:

- `select_next_some()`, а не `.next()`: **пустой `FuturesUnordered` внутри
  `select!` возвращает `Ready(None)` мгновенно и на каждом обороте** — цикл
  раскручивается в 100% CPU и никогда не засыпает. Сторож «не возвращался в
  poll» это **не поймает**: гость возвращается в poll миллион раз в секунду.
- `select_biased!` с событиями интерфейса первыми: при 5000 строк логов в
  секунду честный `select!` со случайным выбором отдаёт клику человека
  1/N оборотов.
- `render` — чистая функция без `await`. Если в `render` появится `.await`,
  снимок станет «размазанным по времени», а модель — возможной к изменению
  в середине отрисовки.

### 0.4. Семь правил, нарушение которых убивает плагин целиком

Не одну задачу — **целиком**, вместе со всеми окнами, процессами и
шестичасовой очередью агентов:

1. Никогда `pollable.block()`, `blocking-read`, `blocking-write-and-flush`.
2. Никакой синхронной работы дольше ~1 мс без `cx.yield_now()`: разбор
   большого файла, сериализация, sha256, цикл по 3000 путям.
3. Файловые операции WASI **синхронны** (в `wasi:filesystem` p2 pollable у
   файла всегда готов; полноценного асинхронного файлового ввода-вывода в
   p2 нет — **не проверял, но так устроен интерфейс**). Значит запись 5 МБ
   лога — это стоп циклу на время записи. Буферизовать, писать кусками.
4. `RefCell` нельзя держать через `await`. Отсюда `cx.with`.
5. У каждого ресурса хоста (процесс, поток, таймер, соединение) — **явный
   владелец и явное правило смерти**. «Плагин всегда жив» означает, что
   утечка тоже всегда жива.
6. Плавное завершение не бывает в `Drop`. `Drop` синхронен — в нём нельзя
   «послать SIGTERM, подождать 3 с, послать SIGKILL». Нужен **жнец**:
   отдельная задача, которая переживает отменённую.
7. Паника = trap = смерть всей инстанции. Под `wasm32-wasip2` Rust по
   умолчанию `panic = "abort"` (**не проверял для нашей сборки**), поэтому
   **SDK не может изолировать панику одной задачи**. Один `unwrap()` в
   редкой ветке убивает очередь на шесть часов. Это принципиальная цена
   Модели 2: в Модели 1 с рабочими инстанциями паника убивает одного рабочего.

### 0.5. Что видит сторож — и чего он не видит

Сторож из `models.md` меряет **«сколько гость не возвращался в `poll`»**.
Предлагаю два порога: мягкий 250 мс (значок «плагин тормозит» в полосе
состояния, запись в лог демона с именем последнего события) и жёсткий 2 с
(дроп `run()`, смерть поколения, перезапуск с `started { pending }`).

У этого сторожа три слепые зоны, и каждая всплывёт на наших задачах:

- **Горячий холостой ход** (пункт про `FuturesUnordered` выше, или поток,
  который читают по 1 байту): гость честно возвращается в poll, ест ядро,
  сторож молчит. Нужен **второй губернатор — по CPU**: доля ядра на плагин
  за скользящее окно.
- **Потоп на выходе**: гость не тормозит, он публикует снимок по 240 КБ
  двадцать раз в секунду в три окна (задача 4). Плагин здоров, мертва
  отрисовка и WebSocket. Нужен **третий губернатор — по байтам/публикациям
  в секунду** с урезанием и явным «плагин ограничен».
- **Время внутри хостового импорта**. Эпохи не прерывают гостя, пока
  управление у хоста (известная дыра из брифа для WASI-файлов). Если
  `fs.read` на NFS встал на 8 с, гость «не возвращался в poll» 8 с не по
  своей вине. Сторож обязан **вычитать время, проведённое внутри импортов**,
  иначе он будет убивать плагины за лаги диска.

Отдельно про `started { pending }`: **повторять можно только события
контекста** (`view-opened`, `view-context`, `config-changed`). Повтор
`action` после перезапуска — это второй `merge` того же PR и второй
`git worktree add`. Либо не повторять действия, либо у каждого действия
ключ идемпотентности.

### 0.6. Сводка добавлений к хосту (подробности — в задачах)

| Добавление | Зачем | Общее или частное | Цена хосту |
|---|---|---|---|
| `ui.text-sink(view, key, cap_lines) -> output-stream` + `set-filter/set-paused` | живой лог: 2000–5000 строк, байты мимо памяти гостя, хост уже умеет ANSI своим терминальным движком | **общее** (задачи 3, 4, 5) | средняя: узел-лог + кольцо + splice; переиспользует terminal-engine |
| кэш последнего снимка на представление у хоста + `view-resumed` | гость толкает снимок, хосту неоткуда взять картинку после reconnect | **общее**, обязательно | малая |
| `process.spawn(process_group: true)`, `kill(sig, group)` | `just test` → `cargo` → `rustc`; без группы остаются сироты | **общее** (3, 4, 5) | малая |
| `wasi:clocks/wall-clock` | история запусков, «N минут назад», TTL кэша | **общее** | нулевая (стандарт) |
| `window.reveal(view, target)` | «показать сессию» обязано попасть в **своё** окно | **общее** | малая |
| `download`: `resume`, редиректы внутри allowlist | 200 МБ архив; релиз GitHub редиректит на CDN | **общее** | малая |
| режим «долгоживущий ответ» у `wasi:http` (таймаут на первый байт и на простой, не на всю жизнь) | `/events` Docker живёт часами | **общее** | малая, но обязательна |
| `sessions.screen-tail` с потолком частоты у хоста | спиннер агента = 30 обновлений/с × 20 строк × 3 сессии | **общее** | малая |
| `net.connect-unix(path)` | Docker/Podman/systemd; в WASI 0.2 unix-сокетов нет | **общее**, но задача 5 обходится CLI | средняя |
| узел `sparkline`/`bars` | метрики CPU/память | **общее**, но есть обход блоками `▁▂▃` | малая |
| губернаторы CPU и трафика рядом со сторожем | слепые зоны 0.5 | **общее**, обязательно | средняя |

---

## 1. Задача 1 — `lsp-diag`

### 1.1. Раскладка

**Задачи в цикле.** На каждый worktree с живым сервером — ровно четыре:

| Задача | Что ждёт | Почему отдельная |
|---|---|---|
| `writer` | `async-channel` с кадрами | stdin один, кадр JSON-RPC обязан уйти целиком; две задачи, пишущие вперемешку, порвут `Content-Length` |
| `reader` | `stdout` | разбор рамок `Content-Length`, диспетчеризация |
| `stderr_drain` | `stderr` | **без него труба на 64 КБ заполняется и сервер встаёт**; выглядит как «LSP завис» |
| `waiter` | `wait()` | выход → backoff → перезапуск |

Плюс на весь плагин: насос событий (в SDK), кадр публикации (в SDK), задача
fs-watch на worktree (ещё по одной на worktree), и максимум одна задача
установки. **Два worktree, три окна: 2×5 + 2 = 12 задач.** Память задач
ничтожна (futures в килобайтах); дорогое — буферы: кольцо stderr 200 строк
(~20 КБ) и карта диагностик (крупный проект: 3000 диагностик × ~200 Б =
600 КБ на worktree; арифметика, не замер).

**Владение.** Сервер принадлежит **рантайму**, не представлению
(`Owner::Runtime`). Иначе закрытие окна убивало бы сервер второму окну.
Разделение по представлениям — счётчиком ссылок на ключ worktree.

**Разделение между представлениями и окнами.** `Model.diags: HashMap<WtKey,…>`
общая; у представления своё: фильтр, маска уровней, раскрытые узлы дерева,
worktree из контекста. Три окна на двух worktree — это три записи в
`views`, две в `servers`; ничего не путается по построению, потому что ключ
везде worktree, а не окно.

**Переживание.**
- *reconnect окна* — ничего не происходит, хост перерисовывает кэш снимка.
- *перезапуск плагина* — умирают оба сервера и карта диагностик. Бинарник на
  диске цел (`data/manifest.json` + `data/bin/<version>/…`). После старта
  приходит `view-opened` на каждое представление, серверы поднимаются заново,
  диагностики сервер пересчитает сам за 2–20 с. Чтобы панель не была пустой,
  пишу «последние известные» диагностики на диск при каждом
  `publishDiagnostics` — нет, **не при каждом**: раз в 5 с с коалесингом,
  иначе это 50 записей файла в секунду при индексации (см. ловушку 3).
- *перезапуск демона* — то же самое; скачанный архив на месте.

**Скачивание.** `molf:download(url, dest, unpack, sha256)` — байты **мимо
памяти гостя**. Это не удобство, а необходимость: 200 МБ через линейную
память при `StoreLimits` 64 МБ — мгновенный trap. sha256 тоже считает хост:
если считать в госте крейтом `sha2`, надо прочитать 200 МБ через гостя
кусками — 3200 синхронных чтений по 64 КБ, ~200 мс цикла даже при идеальной
нарезке с `yield_now`.

**Слежение за файлами: беру `molf:fs-watch`, не опрос.** Цена опроса:
обход дерева rust-проекта (15–60 тыс. файлов с `target/`) — это `stat` на
каждый, десятки миллисекунд в лучшем случае, и всё это **синхронные** вызовы
WASI, то есть стоп циклу. Раз в 2 с × 3 окна — плагин просто стоит. Цена
fs-watch: у хоста inotify/FSEvents на worktree (один на worktree, не на
представление), дебаунс у хоста. Выбор очевиден.

### 1.2. Код

```rust
// lsp-diag. Крейты: serde + serde_json (JSON-RPC), futures, async-channel.
// sha2 НЕ нужен — хеш считает хост в download.

type WtKey = String;                       // канонический путь worktree

struct Model {
    cfg:     Cfg,                          // path?, level, exclude[], editor
    install: Install,                      // зеркало data/manifest.json (durable)
    servers: HashMap<WtKey, Slot>,         // live
    diags:   HashMap<WtKey, BTreeMap<FileUri, Vec<Diag>>>, // live (+снимок на диск)
    views:   HashMap<ViewId, ViewState>,   // per-view
    install_job: Option<InstallJob>,       // прогресс на панели
}

struct Slot {
    refs: usize,                 // сколько представлений смотрит на этот worktree
    server: Option<Rc<Server>>,
    idle_kill: Option<Task<()>>, // таймер 60 с
    fails: u32, backoff_ms: u64, // 1000,2000,…,60000; после 5 — кнопка Restart
    last_error: Option<String>,
}

struct Server {
    tx: async_channel::Sender<Vec<u8>>,  // единственная дорога в stdin, глубина 64
    open: RefCell<HashSet<FileUri>>,     // какие документы мы «открыли»
    _tasks: Vec<Task<()>>,               // дроп Server = дроп задач = kill процесса
}

// ── вход/выход представления: счётчик ссылок и таймер 60 с ─────────────
fn attach(m: &mut Model, view: ViewId, wt: WtKey, cx: &Cx) {
    m.views.insert(view, ViewState::new(wt.clone()));
    let slot = m.servers.entry(wt.clone()).or_default();
    slot.refs += 1;
    slot.idle_kill = None;               // дроп хендла = отмена таймера гашения
    if slot.server.is_none() { ensure_server(m, wt, cx); }
}

fn detach(m: &mut Model, view: ViewId, cx: &Cx) {
    let Some(v) = m.views.remove(&view) else { return };
    let Some(slot) = m.servers.get_mut(&v.wt) else { return };
    slot.refs -= 1;
    if slot.refs > 0 { return; }
    let (wt, cx2) = (v.wt.clone(), cx.clone());
    // ЛОВУШКА: если эта задача захватит Rc<Server>, счётчик ссылок никогда
    // не дойдёт до нуля и сервер не умрёт — на каждый когда-либо открытый
    // worktree останется процесс. Захватываем ТОЛЬКО ключ.
    slot.idle_kill = Some(cx.spawn(async move {
        cx2.sleep(Duration::from_secs(60)).await;
        cx2.with(|m| if let Some(s) = m.servers.get_mut(&wt) {
            if s.refs == 0 { s.server = None; }   // дроп → задачи → процесс
        });
    }));
}

// ── поднять сервер: установка при необходимости, четыре задачи ─────────
fn ensure_server(m: &mut Model, wt: WtKey, cx: &Cx) {
    let bin = match m.cfg.server_path.clone().or_else(|| m.install.binary.clone()) {
        Some(b) => b,
        None => { start_install(m, cx); return; }   // панель покажет прогресс
    };
    let p = match cx.process().spawn(Spawn {
        command: vec![bin, "--stdio".into()],
        cwd: Some(wt.clone()), env: m.cfg.env.clone(),
        stdin: Pipe, stdout: Pipe, stderr: Pipe,
        process_group: true,          // добавление, см. задачу 4
        owner: Owner::Runtime,        // живёт с плагином, не с представлением
    }) { Ok(p) => Rc::new(p), Err(e) => { note_fail(m, &wt, e, cx); return } };

    let (tx, rx) = async_channel::bounded::<Vec<u8>>(64);   // backpressure на запись
    let mut tasks = Vec::with_capacity(4);

    tasks.push(cx.spawn({ let (p, cx) = (p.clone(), cx.clone()); async move {
        let mut si = p.stdin();
        while let Ok(frame) = rx.recv().await {
            if si.write_all(&frame).await.is_err() { break; }   // async, через pollable
        }
        drop(cx);
    }}));

    tasks.push(cx.spawn({ let (p, wt, cx) = (p.clone(), wt.clone(), cx.clone()); async move {
        let mut r = FrameReader::new(p.stdout(), 8 * 1024 * 1024); // потолок кадра
        loop {
            match r.next().await {                 // Content-Length → JSON
                Ok(Some(msg)) => cx.with(|m| on_rpc(m, &wt, msg)),
                Ok(None) => break,                 // EOF
                Err(e)   => { cx.with(|m| note_err(m, &wt, e)); break }
            }
        }
    }}));

    // Сток stderr. Без него сервер встаёт на заполненной трубе — и это
    // выглядит как «LSP завис», а не как «мы забыли читать».
    tasks.push(cx.spawn({ let (p, cx) = (p.clone(), cx.clone()); async move {
        let (mut se, mut buf, mut tail) = (p.stderr(), [0u8; 8192], RingLog::new(200));
        while let Ok(n) = se.read(&mut buf).await {
            if n == 0 { break; }
            tail.push(&buf[..n]);
        }
        cx.with(|m| m.stderr_tail = tail);
    }}));

    tasks.push(cx.spawn({ let (p, wt, cx) = (p.clone(), wt.clone(), cx.clone()); async move {
        let st = p.wait().await;
        cx.with(|m| on_exit(m, wt, st, &cx));      // backoff, перезапуск, ошибка
    }}));

    let srv = Rc::new(Server { tx, open: Default::default(), _tasks: tasks });
    m.servers.get_mut(&wt).unwrap().server = Some(srv.clone());
    send_rpc(&srv, initialize_params(&wt));
    spawn_fs_watch(m, wt, srv, cx);
}

// ── fs-watch: главное место, где легко встать на 600 мс ────────────────
fn spawn_fs_watch(m: &mut Model, wt: WtKey, srv: Rc<Server>, cx: &Cx) {
    let (globs, excl, cx2) = (m.cfg.globs.clone(), m.cfg.exclude.clone(), cx.clone());
    cx.spawn_detached("fs-watch", async move {
        let mut w = cx2.fs_watch(&wt, &globs, &excl);   // дебаунс у хоста
        while let Some(batch) = w.next_batch().await {
            // ЛОВУШКА: `cargo build` меняет 3000 файлов разом. Читать каждый —
            // 3000 СИНХРОННЫХ read по ~0,2 мс = 600 мс полной остановки
            // плагина во всех окнах (арифметика, не замер).
            let hot: Vec<_> = batch.into_iter()
                .filter(|p| srv.open.borrow().contains(p))
                .take(50)                                  // жёсткий потолок
                .collect();
            for chunk in hot.chunks(8) {
                for p in chunk {
                    match read_capped(p, 2 * 1024 * 1024) {   // файл > 2 МБ пропускаем
                        Ok(text) => send_rpc(&srv, did_change(p, text)),
                        Err(_) => { srv.open.borrow_mut().remove(p); }
                    }
                }
                cx2.yield_now().await;   // вернуться в poll: клик человека важнее
            }
        }
    });
}

// ── скачивание с прогрессом и отменой ──────────────────────────────────
fn start_install(m: &mut Model, cx: &Cx) {
    let cx2 = cx.clone();
    let job = cx.spawn(async move {
        let rel: Release = cx2.http().get_json(&format!(
            "https://api.github.com/repos/{}/releases/latest", REPO)).await?;
        let asset = rel.pick(platform())?;               // из wasi:filesystem/manifest
        let sha: String = cx2.http().get_text(&asset.sha_url).await?
            .split_whitespace().next().unwrap_or("").into();
        let dl = cx2.download(Download {
            url: asset.url, dest: data_dir().join("bin").join(&rel.tag),
            unpack: asset.unpack, sha256: Some(sha),
            resume: true,                                 // добавление
        })?;
        let mut prog = dl.progress();
        // Прогресс приходит часто; публикуем не чаще кадра — SDK коалесит,
        // но сам поток надо дочитывать, иначе хост встанет на нём.
        while let Some(p) = prog.next().await {
            cx2.with(|m| m.install_job.as_mut().map(|j| j.done = p));
        }
        let path = dl.finish().await?;                    // здесь же проверка sha256
        cx2.make_executable(&path).await?;
        cx2.with(|m| { m.install.commit(&rel.tag, &path); m.install_job = None;
                       restart_all(m, &cx2); });
        Ok::<_, Error>(())
    });
    // Хендл лежит в модели: кнопка «Отмена» = m.install_job = None → дроп →
    // хост обрывает скачивание, .part остаётся, следующий запуск продолжит.
    m.install_job = Some(InstallJob { task: job, done: 0, total: 0 });
}
```

### 1.3. По требованиям

| # | Вердикт | Почему |
|---|---|---|
| 1. Установка с прогрессом, sha256, распаковка | **выполнено, с двумя добавлениями** | Прогресс — поток `download`. sha256 и распаковка у хоста (иначе 200 МБ через 64-мегабайтную память = trap). Добавления: **`resume: true`** (без него отмена на 180 МБ — это 180 МБ заново) и **редиректы внутри allowlist**: релизный ассет GitHub редиректит на `objects.githubusercontent.com`, манифест обязан разрешать и его. Оба — **общие**. |
| 2. Долгоживущий сервер, JSON-RPC по stdio, один на worktree, гашение через 60 с | **выполнено** | Это самая сильная сторона Модели 2: процесс и два потока просто лежат в памяти гостя между событиями. Счётчик ссылок + отменяемый таймер — 20 строк. В модели «плагин мёртв между вызовами» это потребовало бы держать состояние у хоста. |
| 3. Слежение за файлами → `didChange` | **выполнено, с оговоркой** | Выбрал `fs-watch`; цена опроса посчитана выше — он несовместим с однопоточным циклом. Оговорка по существу задачи: у molf **нет редактора и нет открытых буферов**, поэтому «`didOpen`/`didChange`» — это чтение файла с диска и полная синхронизация текста. Для файлов, которые мы не «открывали», правильнее `workspace/didChangeWatchedFiles`. Делаю оба. |
| 4. Панель: фильтр, дерево по файлам, клик → `send-text`, счётчик в полосе состояния | **выполнено** | Все узлы есть (`field`, `checkbox`, `tree`, `list`). Счётчик — `window.set-status-item(view, …)` **на каждое представление отдельно**; хост обязан сам чистить его при закрытии представления, иначе останется призрак. Клик → `sessions.send-text(active, "vim +12 src/a.rs\n")`; строку собираю по шаблону из настроек. |
| 5. Настройки, перезапуск сервера на лету | **выполнено** | `config-changed` → `m.servers.values_mut().for_each(|s| s.server = None)` → дроп → процессы убиты → `ensure_server` заново. Занимает один оборот цикла. |
| 6. Backoff, 5 попыток, кнопка, отмена скачивания, переживание перезагрузки | **выполнено** | Backoff в `waiter`. Отмена — дроп хендла. Бинарник durable. Оговорка: **диагностики не durable** — после перезапуска панель пуста 2–20 с. Лечится снимком диагностик на диск раз в 5 с с пометкой «stale». |
| 7. Три окна, два worktree, два сервера | **выполнено** | Ключ везде — worktree. Единственное, что per-view, — фильтры и раскрытые узлы. |

### 1.4. Где автор ошибётся молча

1. **Не сделает сток `stderr`.** Никакой ошибки, никакого лога: через
   несколько минут rust-analyzer пишет 64 КБ в трубу, блокируется на записи и
   перестаёт отвечать. Симптом — «LSP тормозит», диагноз ищут в LSP.
2. **Повесит таймер гашения на `Rc<Server>`.** Счётчик ссылок не дойдёт до
   нуля, процесс останется. За рабочий день — десяток rust-analyzer'ов по
   1–2 ГБ каждый. Утечка не видна на панели, видна в `htop`.
3. **Прочитает 3000 изменённых файлов в одном обороте** (или посчитает
   sha256 в госте). 600 мс паузы, сторож на мягком пороге, а при холодной
   сборке большого проекта — и на жёстком, и тогда умрёт всё.
4. **Соберёт JSON-RPC кадр из двух задач.** Если ответ на `initialize` и
   `didChange` пишутся разными задачами прямо в stdin, они перемешаются
   посреди тела. Симптом — сервер отвечает `Parse error` на четвёртом
   сообщении. Отсюда единственный `writer` и канал.

### 1.5. Что увидит человек

- **Сервер завис** (не отвечает, но живой). Ничего не ломается: `reader`
  просто спит в poll, остальной плагин работает, другие окна живые. Но и
  сказать об этом некому — **нужен дедлайн на запрос**, которого автор не
  напишет. Кладу в SDK `cx.race(req, cx.sleep(5s))` и показываю «server not
  responding» с кнопкой Restart.
- **Сеть отвалилась при скачивании**: `download` вернёт ошибку, панель —
  «Download failed: …» и кнопку Retry, `.part` остался.
- **Отмена**: мгновенно; полоса прогресса замирает на «Cancelled», файл
  `.part` сохранён, следующая попытка продолжит с того же байта.
- **Плагин упал** (паника где угодно, хоть в разборе YAML настроек): trap →
  инстанция мертва → **оба сервера убиты** (процессы принадлежат стору) →
  скачивание оборвано → панели во всех трёх окнах показывают последний
  кэшированный снимок (выглядят живыми!) секунду, потом хост перезапускает
  и шлёт `started { pending }` с `view-opened`. Всё поднимается заново,
  индексация с нуля. Третье падение — плагин выключен до перезапуска демона.
- **Сторож**: мягкий порог — значок «lsp-diag тормозит» и запись «последнее
  событие: fs-watch batch, 612 мс». Жёсткий — то же, что падение.

---

## 2. Задача 2 — `gh-prs`

### 2.1. Раскладка

**Задачи.** Постоянных мало, временных — ограниченно:

| Задача | Живёт | Заметка |
|---|---|---|
| `scheduler` | всегда | ждёт «видимо хоть одно представление» + интервал |
| `device_flow` | только во время авторизации | интервал от сервера, `slow_down` |
| `fetch × N` | секунды | **семафор на 4**; иначе три окна × «Обновить» = 30 запросов |
| `action × N` | секунды | approve/merge/checkout |

Итого в покое: 1 задача + SDK. Под нагрузкой — до ~8. Это дёшево.

**Владение и разделение.** Модель — по репозиториям
(`prs: HashMap<RepoKey, RepoState>` с `etag`, `items`, `fetched_at`).
Представление даёт репозиторий из контекста проекта; вкладка «Все» —
объединение. Per-view: активная вкладка, строка поиска, раскрытая карточка и
**черновик текста review** — последнее важно: человек набрал три абзаца
«request changes», в другом окне сработало фоновое обновление, и если
черновик жил в общей модели, его затрёт.

**Отмена висящих запросов при закрытии последней панели.** Держу
`in_flight: HashMap<ReqId, Task<()>>`; при `views.is_empty()` —
`in_flight.clear()`. Дроп хендла роняет future, future роняет ресурс
`wasi:http`, хост рвёт соединение. Это работает **только** если задачи
запущены через `cx.spawn` с сохранённым хендлом, а не `spawn_detached`.

**Гейт по видимости.** `visible: HashSet<ViewId>`; счётчик, не флаг (ловушка
ниже). `Flag` — крошечный async-примитив (`futures::channel::oneshot` в
цикле или `async-lock::Event`).

**Переживание.**
- *reconnect* — прозрачно.
- *перезапуск плагина/демона* — токен в `molf:secrets` (не в памяти гостя как
  единственная копия), снимок PR в `data/snapshot.json`, «что я уже
  показывал» в `data/seen.json`. Панель сразу рисует вчерашние данные с
  пометкой, потом обновляется.

**Секрет: куда.** Кладу в `molf:secrets` с реализацией «keyring ОС, если есть,
иначе файл 0600 **в состоянии демона, а не в папке данных плагина**».
Обоснование: папка данных — это WASI preopen, то есть обычный каталог,
видимый и гостю, и пользователю, и `grep -r` по домашней папке, и бэкапу.
Токен в нём ничем не лучше конфига. В хранилище демона гость видит только
значение, которое сам попросил по ключу, и хост может это логировать и
отзывать. Три правила сверху: (1) ключ = `plugin-id + GH_HOST + "token"`,
(2) значение **никогда** не попадает в снимок (снимок уходит по WebSocket во
все окна и в любой дамп состояния), (3) хост редактирует значения секретов из
своих логов.

### 2.2. Код

```rust
// gh-prs. Крейты: wstd (http), serde/serde_json, futures, async-lock
// (Semaphore, Event), getrandom→wasi:random (джиттер).

struct Model {
    cfg: Cfg,                                   // interval, orgs[], gh_host
    auth: Auth,                                 // None | Device{code,url,expires} | Ok
    repos: HashMap<RepoKey, RepoState>,         // live + зеркало data/snapshot.json
    rate: Rate,                                 // remaining, reset_at, retry_after
    net: Net,                                   // online | offline{since, backoff}
    views: HashMap<ViewId, ViewState>,          // per-view: tab, search, open_card, draft
    visible: HashSet<ViewId>,
    in_flight: HashMap<ReqId, Task<()>>,
    gate: Rc<Event>,                            // «есть видимая панель»
    sem: Rc<Semaphore>,                         // 4 одновременных запроса
}

struct RepoState { items: Vec<Pr>, etag: Option<String>, fetched_at: Instant, stale: bool }

// ── планировщик: один на весь плагин ───────────────────────────────────
fn spawn_scheduler(cx: &Cx) {
    let cx = cx.clone();
    cx.spawn_detached("scheduler", async move {
        loop {
            // 1. ждём, пока хоть одно представление видимо
            let gate = cx.with(|m| m.gate.clone());
            gate.listen().await;                       // мгновенно, если уже открыт

            // 2. интервал ИЛИ backoff, если мы в offline/rate-limit
            let (wait, why) = cx.with(|m| m.next_wait());
            if wait > Duration::ZERO {
                // race с воротами: если панель скрыли — просыпаемся и ждём заново
                futures::select! {
                    _ = cx.sleep(wait).fuse() => {}
                    _ = gate.closed().fuse()  => continue,
                }
                let _ = why;
            }
            refresh_all(&cx).await;
        }
    });
}

async fn refresh_all(cx: &Cx) {
    let repos = cx.with(|m| m.repos_in_context());     // объединение по всем views
    // Ограниченный параллелизм: три окна на трёх проектах — это три репо,
    // но вкладка «Все» на большой организации — двадцать. Без семафора
    // лимит GitHub выгорает за пару минут.
    let mut jobs = futures::stream::iter(repos)
        .map(|r| fetch_repo(cx.clone(), r))
        .buffer_unordered(4);
    while let Some(res) = jobs.next().await {
        cx.with(|m| m.absorb(res));                    // сюда же — сравнение снимков
    }
    cx.with(|m| m.persist_snapshot());                 // синхронная запись, ~50 КБ
}

async fn fetch_repo(cx: Cx, repo: RepoKey) -> Result<RepoDelta, Error> {
    let _permit = cx.with(|m| m.sem.clone()).acquire().await;

    for attempt in 0..3 {
        // Пауза по лимиту ДО запроса, а не после 403.
        if let Some(until) = cx.with(|m| m.rate.blocked_until()) {
            cx.sleep_until(until).await;
        }
        let etag = cx.with(|m| m.repos.get(&repo).and_then(|r| r.etag.clone()));
        let mut req = cx.http()
            .get(&format!("https://{}/repos/{}/pulls?per_page=50", cx.host(), repo))
            .header("accept", "application/vnd.github+json")
            .bearer(cx.secrets().get("token").await?);    // НИКОГДА не в снимок
        if let Some(e) = &etag { req = req.header("if-none-match", e); }

        // Дедлайн ОБЯЗАТЕЛЕН. Без него карточка крутит спиннер вечно —
        // остальной плагин при этом жив, и никто не догадается.
        let resp = match cx.race(req.send(), cx.sleep(Duration::from_secs(15))).await {
            Ok(r) => r?,
            Err(_timeout) => { backoff(&cx, attempt).await; continue }
        };
        cx.with(|m| m.rate.absorb_headers(resp.headers()));

        match resp.status() {
            304 => { resp.consume().await;               // тело дочитать/уронить
                     return Ok(RepoDelta::NotModified(repo)) }
            200 => { let etag = resp.header("etag").map(Into::into);
                     // Пагинация по cursor: страницы по 50, не больше 6 подряд,
                     // между страницами — yield, чтобы разбор не встал стеной.
                     let items = read_pages(&cx, resp).await?;
                     return Ok(RepoDelta::Fresh { repo, items, etag }) }
            403 | 429 => {                                // Retry-After / лимит
                     let wait = resp.retry_after().unwrap_or(Duration::from_secs(60));
                     cx.with(|m| m.rate.pause(wait));
                     cx.sleep(wait).await; }
            s if s >= 500 => backoff(&cx, attempt).await,
            s => return Err(Error::Http(s, resp.text().await?)),
        }
    }
    Err(Error::Retries)
}

async fn backoff(cx: &Cx, attempt: u32) {
    let base = 500u64 << attempt;                          // 0,5 / 1 / 2 с
    let jitter = cx.random_u64() % (base / 2 + 1);         // wasi:random
    cx.sleep(Duration::from_millis(base + jitter)).await;
}

// ── device flow ────────────────────────────────────────────────────────
fn start_device_flow(m: &mut Model, cx: &Cx) {
    let cx2 = cx.clone();
    m.auth_task = Some(cx.spawn(async move {
        let d: DeviceCode = cx2.http()
            .post_form(&format!("https://{}/login/device/code", cx2.host()),
                       &[("client_id", CLIENT_ID), ("scope", "repo read:org")])
            .send().await?.json().await?;
        cx2.with(|m| m.auth = Auth::Device {
            code: d.user_code.clone(), url: d.verification_uri.clone(),
            expires_at: Instant::now() + Duration::from_secs(d.expires_in) });
        // Кнопка «Открыть браузер» зовёт window.open-url — выбран он, а не
        // процесс xdg-open: хост уже знает про macOS/Linux/Wayland, а спавн
        // процесса ради этого — лишнее право в манифесте.
        let mut interval = Duration::from_secs(d.interval.max(5));
        loop {
            cx2.sleep(interval).await;
            let r: TokenResp = cx2.http().post_form(…).send().await?.json().await?;
            match r.error.as_deref() {
                None => { cx2.secrets().set("token", &r.access_token.unwrap()).await?;
                          cx2.with(|m| { m.auth = Auth::Ok; });
                          return Ok(()) }
                // slow_down ОБЯЗАН увеличивать интервал. Игнорируешь —
                // GitHub банит приложение (не пользователя) за долбёжку.
                Some("slow_down")           => interval += Duration::from_secs(5),
                Some("authorization_pending") => {}
                Some("expired_token")       => { cx2.with(|m| m.auth = Auth::Expired);
                                                 return Ok(()) }
                Some(e) => return Err(Error::Auth(e.into())),
            }
        }
    }));
}

// ── видимость: счётчик, не флаг ────────────────────────────────────────
fn on_visibility(m: &mut Model, view: ViewId, vis: bool) {
    let was = !m.visible.is_empty();
    if vis { m.visible.insert(view) } else { m.visible.remove(&view) };
    let now = !m.visible.is_empty();
    // ЛОВУШКА: булев флаг вместо множества — скрыли ОДНО из трёх окон,
    // а фоновое обновление встало для всех.
    match (was, now) {
        (false, true) => { m.gate.notify(); m.request_refresh_now(); }
        (true, false) => { m.gate.close(); m.in_flight.clear(); }   // рвём запросы
        _ => {}
    }
}
```

### 2.3. По требованиям

| # | Вердикт | Почему |
|---|---|---|
| 1. Device flow, браузер, опрос, секрет | **выполнено** | `open-url` у хоста (обоснование в коде). Опрос с `interval`/`slow_down` — естественно ложится на `cx.sleep` в задаче. Секрет — `molf:secrets` в хранилище демона, не в папке данных (обоснование в 2.1). |
| 2. REST+GraphQL, пагинация, ETag, лимиты, таймауты, 3 ретрая, отмена | **выполнено, с одной оговоркой** | Оговорка: **у GraphQL нет ETag** — это POST, условные запросы не работают. Поэтому списки беру REST (дёшево и с 304), а GraphQL только для раскрытой карточки (файлы, CI) по требованию. Таймаут — `race` с таймером; **это единственный способ**, `wasi:http` сам даёт таймауты, но полагаться на единственный слой рискованно. Отмена — дроп хендлов. |
| 3. Обновление раз в 60 с только при видимой панели | **выполнено** | Ворота + `race(sleep, gate.closed())`. Сразу после появления — `request_refresh_now`. |
| 4. Вкладки, поиск, карточка, действия | **выполнено** | Узлы есть все (`tabs`, `field`, `tree`/`list`, многострочное `field`, `button`). `merge` — двухшаговое состояние в per-view (`confirm: Option<PrId>`), не модальное окно. `checkout` — процесс в cwd worktree; **обязательно сначала `git status --porcelain`**: `git switch` на грязном дереве либо откажет, либо утащит изменения; молча «переключить ветку» под работающим агентом — это потеря работы. |
| 5. Уведомления по сравнению со снимком на диске | **выполнено** | `data/seen.json`: множество `(pr_id, state_hash)`. Пишу **после** отправки уведомления, атомарно. Иначе после падения между двумя шагами человек получит уведомление второй раз или не получит вовсе. |
| 6. Настройки, три окна, фильтр по репо контекста | **выполнено** | Модель по репозиториям, представление по контексту. «Все» — объединение без фильтра. Смена `GH_HOST` = смена ключа секрета + сброс всех ETag (иначе условные запросы уйдут на другой сервер с чужим ETag). |
| 7. Offline, «N минут назад», backoff до 10 мин | **выполнено** | `net.offline_since` на монотонных часах; backoff 1→2→4→…→600 с; любой успешный ответ сбрасывает. Панель рисует `repos[*].items` с пометкой. |

Новые импорты: **`wasi:clocks/wall-clock`** — для абсолютных дат в карточке
(«обновлён 3 окт»), монотонных не хватает. Общее, ничего не стоит. Узлов UI
новых нет.

### 2.4. Где автор ошибётся молча

1. **`cx.spawn(async {…});` без присваивания.** При семантике «дроп хендла =
   отмена» это немедленная отмена: запрос не уходит, ошибки нет, панель
   молча пустая. Лечится только `#[must_use]` на хендле и отдельным
   `spawn_detached`. Считаю это **самой опасной ловушкой всей модели** —
   она бьёт ровно по тому месту, где автор писал `tokio::spawn` десять лет.
2. **Токен в снимок.** Достаточно отладочной строки `mono(format!("{req:?}"))`
   — и токен уезжает по WebSocket во все окна, в лог протокола и в любой
   дамп. Никакой ошибки. Нужен хостовой «грязный» тип для секретов
   (`Secret<String>` в SDK, у которого `Debug` печатает `***`).
3. **Флаг видимости вместо счётчика.** Одно скрытое окно из трёх глушит
   обновление для всех. Симптом: «панель не обновляется, но у коллеги
   работает».
4. **Нет дедлайна на запрос.** В Модели 2 это не заметно сразу — плагин
   остаётся отзывчивым, — поэтому висящий спиннер живёт неделями.
5. **Не дочитать тело 304/ошибки.** Ресурс `incoming-body` не освобождён,
   соединение не вернулось в пул, через сотню обновлений упираемся в
   потолок соединений хоста.

### 2.5. Что увидит человек

- **Сервер не отвечает** (TCP открыт, ответа нет): через 15 с карточка
  показывает «timeout, retry 1/3», через ~20 с — «offline, обновлено 4 минуты
  назад», интервал уходит в backoff. Остальные вкладки и другие плагины
  живые — **это то, ради чего модель выбирали**.
- **Отмена** (закрыли последнюю панель): запросы рвутся за один оборот цикла,
  соединения закрываются хостом; фоновое обновление встаёт.
- **Плагин упал**: токен цел (он в хранилище демона), снимок цел (на диске),
  `seen.json` цел. После перезапуска панель мгновенно рисует вчерашние
  данные с пометкой «stale» и уходит обновляться. **Если бы `pending`
  повторял действия** — повторился бы `merge`; поэтому повторяем только
  события контекста.
- **Сторож** здесь почти не при делах: все задачи ждут сеть, цикл свободен.
  Единственный реальный сценарий — разбор ответа на 5000 PR в одном обороте
  (`serde_json` на 8 МБ ≈ 60–150 мс, арифметика, не замер): мягкий порог,
  значок «тормозит». Лечится чтением постранично с `yield_now`.

---

## 3. Задача 3 — `swarm`

Это задача, на которой Модель 2 окупается целиком: **очередь обязана жить,
когда панели закрыты**. В модели «плагин оживает на вызов» здесь пришлось бы
заводить рабочие инстанции и гонять сообщения через хост; здесь — просто
задачи в памяти.

### 3.1. Раскладка

**Владение.** Всё, что связано с очередью, принадлежит **рантайму**. Панель —
только окно наблюдения. Формально: `Model.runtime` — структура, время жизни
которой равно времени жизни `run()`; `Model.views` — то, что умирает с окнами.

**Задачи.**

| Задача | Сколько | Живёт |
|---|---|---|
| `scheduler` | 1 | всегда; держит `max_parallel` |
| `yaml_watch` | 1 | всегда; fs-watch на `tasks.yaml` |
| `agent_events` | 1 на запущенную задачу | пока задача идёт |
| `tail` | 1 на **видимую** карточку запущенной задачи | пока карточка видима |
| `reaper` | 0..N, короткие | отмена: Ctrl-C → 5 с → kill |

При `max_parallel = 3` и двух окнах: 1+1+3+3+0 = **8 задач**. `tail` — на
видимую карточку, не на задачу: три окна, смотрящие на одну карточку, делят
один поток (ключ — сессия, счётчик ссылок как в задаче 1).

**Состояние.**
- *durable*: `data/queue.json` — упорядоченный список
  `{id, title, prompt, branch, agent, worktree_mode, status, session_name,
  worktree_path, started_at, result}`. Пишется атомарно **после каждого
  изменения статуса**, но **не чаще раза в 200 мс** (коалесинг), иначе живой
  вывод превратит его в 30 записей/с.
- *live*: `tails: HashMap<SessionId, VecDeque<Line>>` (20 строк),
  `running: HashMap<TaskId, Run>`.
- *per-view*: черновик формы добавления, выбранная карточка, прокрутка.

**Восстановление после перезапуска демона.** Сессии molf — это PTY; при
перезапуске демона **процессы агентов умирают** (если демон не восстанавливает
PTY — по `docs/spec/` это не заявлено). Поэтому честная формулировка:
переживает **очередь**, а не **агенты**. Алгоритм старта:

1. читаю `queue.json`;
2. `sessions.list(filter: name_prefix = "swarm/")`;
3. для каждой задачи в статусе `running`: сессия нашлась → продолжаю следить;
   не нашлась → статус `interrupted`, карточка красная, кнопки
   «перезапустить» / «принять как есть» / «отклонить». **Не перезапускаю
   сама** — агент мог уже сделать половину работы, автоматический повтор
   промпта поверх незакоммиченных изменений хуже, чем вопрос человеку.

Перезапуск **плагина** (новый код) мягче: сессии живы, п.3 их находит и всё
продолжается; теряются только хвосты вывода (перечитаются из `screen-tail`).

### 3.2. Код

```rust
// swarm. Крейты: saphyr или yaml-rust2 (serde_yaml не поддерживается),
// serde_json (queue.json), futures, async-channel.

struct Runtime {                        // живёт с run(), не с панелями
    queue: Vec<Item>,                   // durable-зеркало
    running: HashMap<TaskId, Run>,
    tails: HashMap<SessionId, Tail>,    // 20 строк + refs от представлений
    wake: Rc<Event>,                    // «планировщику есть что делать»
    dirty_since: Option<Instant>,       // коалесинг записи queue.json
}

struct Run {
    session: SessionId,
    worktree: PathBuf,
    _events: Task<()>,                  // подписка на agent-events
    stuck_at: Option<Instant>,          // когда вошли в waiting
    stuck_fired: bool,
}

// ── планировщик ────────────────────────────────────────────────────────
fn spawn_scheduler(cx: &Cx) {
    let cx = cx.clone();
    cx.spawn_detached("scheduler", async move {
        loop {
            let wake = cx.with(|m| m.rt.wake.clone());
            wake.listen().await;
            loop {
                let next = cx.with(|m| {
                    if m.rt.running.len() >= m.cfg.max_parallel { return None }
                    m.rt.queue.iter().find(|i| i.status == Status::Queued).cloned()
                });
                let Some(item) = next else { break };
                cx.with(|m| m.set_status(&item.id, Status::Starting));
                if let Err(e) = start_task(&cx, item.clone()).await {
                    cx.with(|m| m.set_status(&item.id, Status::Failed(e.to_string())));
                }
            }
        }
    });
}

async fn start_task(cx: &Cx, item: Item) -> Result<(), Error> {
    // 1. worktree (если новый) — разовый процесс, ждём
    let wt = if item.new_worktree {
        let dir = cx.with(|m| m.project_root()).join(".swarm").join(&item.id);
        let out = cx.process().run(Run1 {
            command: vec!["git".into(), "worktree".into(), "add".into(),
                          "-b".into(), item.branch.clone(),
                          dir.display().to_string()],
            cwd: cx.with(|m| m.project_root()),
        }).await?;
        if !out.ok() { return Err(Error::Git(out.stderr_tail(2000))) }
        dir
    } else { cx.with(|m| m.project_root()) };

    // 2. сессия с ИМЕНЕМ — это единственный якорь после перезапуска демона
    let name = format!("swarm/{}", item.id);
    let sid = cx.sessions().create(&wt, &agent_command(&item.agent), &name).await?;

    // 3. промпт. Пауза ОБЯЗАТЕЛЬНА: агент ещё рисует свой баннер, и текст,
    //    отправленный в первые 300 мс, уезжает в никуда или в чужой prompt.
    cx.sleep(Duration::from_millis(700)).await;
    cx.sessions().send_text(sid, &format!("{}\n", item.prompt)).await?;

    // 4. подписка на события агента; ОДНА задача на запуск
    let events = cx.spawn({ let (cx, id) = (cx.clone(), item.id.clone()); async move {
        let mut s = cx.sessions().agent_events(sid);
        while let Some(ev) = s.next().await {
            cx.with(|m| on_agent_event(m, &id, ev, &cx));
        }
    }});

    cx.with(|m| { m.rt.running.insert(item.id.clone(), Run {
        session: sid, worktree: wt, _events: events,
        stuck_at: None, stuck_fired: false });
        m.set_status(&item.id, Status::Running); });
    Ok(())
}

// ── «застрял 10 минут»: дедлайн, а не задача на событие ────────────────
fn on_agent_event(m: &mut Model, id: &TaskId, ev: AgentEvent, cx: &Cx) {
    let Some(run) = m.rt.running.get_mut(id) else { return };
    match ev {
        // ЛОВУШКА: соблазн написать `cx.spawn(sleep(10min))` на каждое
        // событие. Агент шлёт события пачками — за час набегут СОТНИ
        // живых таймеров, и все выстрелят.
        AgentEvent::Waiting => { run.stuck_at = Some(Instant::now()); run.stuck_fired = false }
        AgentEvent::Started => { run.stuck_at = None }
        AgentEvent::Done    => { let (id, wt) = (id.clone(), run.worktree.clone());
                                 let cx = cx.clone();
                                 m.rt.spawn_finish(cx, id, wt) }   // git diff --stat
    }
    m.mark_queue_dirty();
}

// один тикер на весь плагин проверяет все дедлайны — вместо N таймеров
fn spawn_stuck_watch(cx: &Cx) {
    let cx = cx.clone();
    cx.spawn_detached("stuck-watch", async move {
        let mut t = cx.interval(Duration::from_secs(15));
        while t.next().await.is_some() {
            let fire: Vec<_> = cx.with(|m| m.rt.running.iter_mut()
                .filter(|(_, r)| !r.stuck_fired
                    && r.stuck_at.is_some_and(|a| a.elapsed() > Duration::from_secs(600)))
                .map(|(id, r)| { r.stuck_fired = true; id.clone() }).collect());
            for id in fire { cx.window().notify(&format!("swarm: {id} is stuck")).await; }
        }
    });
}

// ── отмена: жнец, потому что Drop синхронен ────────────────────────────
fn stop_task(m: &mut Model, id: &TaskId, cx: &Cx) {
    let Some(run) = m.rt.running.remove(id) else { return };
    m.set_status(id, Status::Stopping);
    let (sid, id2, cx2) = (run.session, id.clone(), cx.clone());
    // spawn_detached: этот жнец ОБЯЗАН пережить задачу, которую убивает.
    // Если положить его хендл в Run — дроп Run отменит жнеца, и сессия
    // останется висеть с полуубитым агентом навсегда.
    cx.spawn_detached("reaper", async move {
        let _ = cx2.sessions().send_signal(sid, Signal::Int).await;   // Ctrl-C
        cx2.sleep(Duration::from_secs(5)).await;
        let _ = cx2.sessions().close(sid).await;                      // worktree НЕ трогаем
        cx2.with(|m| { m.set_status(&id2, Status::Cancelled); m.rt.wake.notify(); });
    });
}

// ── живой хвост: один поток на сессию, счётчик от представлений ────────
fn tail_attach(m: &mut Model, view: ViewId, sid: SessionId, cx: &Cx) {
    let t = m.rt.tails.entry(sid).or_insert_with(|| {
        let cx2 = cx.clone();
        Tail { refs: 0, lines: VecDeque::with_capacity(20),
            task: cx.spawn(async move {
                let mut s = cx2.sessions().screen_tail(sid, 20);   // хост уже режет до 20
                while let Some(chunk) = s.next().await {
                    cx2.with(|m| m.rt.push_tail(sid, chunk));      // только замена 20 строк
                }
            })}
    });
    t.refs += 1;
    m.views.get_mut(&view).unwrap().watching = Some(sid);
}
```

### 3.3. По требованиям

| # | Вердикт | Почему |
|---|---|---|
| 1. YAML, слежение, форма, правка, порядок | **выполнено, с оговоркой** | YAML — `saphyr`/`yaml-rust2` (`serde_yaml` снят с поддержки). **Потолок 1 МБ на файл**: разбор 5 МБ YAML в однопоточном цикле — секунды полной остановки, жёсткий порог сторожа. Перетаскивания нет: в словаре UI нет drag. Делаю кнопки вверх/вниз (задача это разрешает). Drag был бы **общим** добавлением (`list` с `reorderable` + событие `reordered`), цена хосту средняя — я бы не брал в v1. |
| 2. worktree + сессия + промпт, `max_parallel`, переживание рестарта | **выполнено, с честной оговоркой** | Переживает **очередь**, а не агенты: перезапуск демона убивает PTY. Восстановление по имени сессии `swarm/<id>` через `sessions.list`. Задачи, чьей сессии нет, становятся `interrupted` и ждут решения человека — автоматический повтор промпта поверх недоделанной работы опаснее паузы. |
| 3. Статус, «застрял 10 мин», `git diff --stat`, принять/отклонить | **выполнено** | Дедлайны проверяет один тикер (см. ловушку). «Принять» = merge процессом, «отклонить» = `git worktree remove`; оба — разовые `process.run` с показом stderr при провале. |
| 4. Последние 20 строк вывода | **выполнено, с добавлением** | `sessions.screen-tail(session, 20)` в `models.md` уже есть — это правильный API: **резку до 20 строк делает хост**, гость не видит мегабайты. Добавление: **потолок частоты у хоста**. Агент со спиннером перерисовывает экран ~30 раз в секунду; 30 × 20 строк × 3 сессии ≈ 1800 строк/с ≈ 150 КБ/с в гостя и столько же обратно в снимках. Хосту надо коалесить до 5–10 Гц. **Общее**. |
| 5. Два окна, одна очередь, «показать сессию» в своём окне | **выполнено, с добавлением** | Очередь в рантайме — оба окна видят одно. `reveal` **обязан** принимать представление: `window.reveal(view, session)`. В `models.md` написано `reveal(session \| view)` — этого мало, иначе фокус уедет в чужое окно. **Общее, малая цена.** |
| 6. Ctrl-C → 5 с → kill, отмена всей очереди, закрытие панели ничего не останавливает | **выполнено** | Жнец (код выше). «Закрытие панели ничего не останавливает» — **бесплатно в этой модели** и есть её главный аргумент. Отмена всей очереди — цикл жнецов + сброс `Queued` в `Cancelled`. |
| 7. Экспорт отчёта в Markdown | **выполнено** | Синхронная запись файла; отчёт по 100 задачам — десятки килобайт, единицы миллисекунд. Больше — писать кусками с `yield_now`. |

### 3.4. Где автор ошибётся молча

1. **Таймер «застрял» на каждое событие.** Сотни живых задач за час, потом
   залп уведомлений. Утечка видна только как медленный рост памяти к
   64-мегабайтному потолку `StoreLimits` — и trap через сутки.
2. **Жнец, отменяемый вместе с задачей.** Положил `Task` жнеца в `Run`,
   удалил `Run` из карты — жнец умер между Ctrl-C и `close`. Агент остался
   с наполовину прерванным состоянием, сессия висит, `max_parallel`
   занят навсегда.
3. **Сериализация всей модели в `queue.json`.** Если `tails` лежат в той же
   структуре и пишутся сериализацией целиком — это 100 КБ синхронной записи
   30 раз в секунду. Плагин стоит колом, сторож ругается, диагноз ищут в
   агентах. Отсюда жёсткое разделение live/durable.
4. **`send_text` сразу после `create`.** Промпт уходит в ещё не готовый TUI
   агента. Ошибки нет — просто задача «запущена» и ничего не делает.
5. **`worktree add` на существующей ветке** без проверки — процесс вернёт
   ненулевой код, а автор посмотрит только на `stdout`.

### 3.5. Что увидит человек

- **Агент завис** (waiting без конца): через 10 минут — уведомление хоста и
  карточка «застрял», кнопка «ответить» с полем. Панель всё это время живая.
- **Сеть/диск встали** (например, `git worktree add` на сетевом диске висит
  30 с): `process.run` — это `await`, цикл свободен, панель живая, карточка в
  «Starting». Если бы автор написал блокирующий вызов — **встало бы всё,
  включая три других агента**.
- **Отмена**: карточка «Stopping» ровно 5 секунд, потом «Cancelled»; worktree
  на месте, как требует задача.
- **Плагин упал**: очередь на диске цела, сессии агентов **живы** (они
  принадлежат демону, а не стору плагина) — это важное свойство: агент
  продолжает работать, пока плагин перезапускается. После старта плагин их
  находит по имени и подхватывает. Три падения — плагин выключен, **агенты
  продолжают работать в своих сессиях**, просто за ними никто не следит.
- **Сторож**: жёсткий порог реалистичен ровно в одном месте — разбор гигантского
  `tasks.yaml` или экспорт отчёта на 10 тыс. строк. Человек увидит замирание
  панели на секунду-две и перезапуск; очередь не пострадает.

---

## 4. Задача 4 — `runner`

Здесь модель бьёт больно, и бьёт не там, где ожидаешь.

### 4.1. Раскладка

**Арифметика, с которой всё начинается.** 5000 строк/с — это:

| Что | Цифра | Оценка |
|---|---|---|
| байт из трубы | 5000 × ~80 Б = **400 КБ/с** | ничто; 7 чтений по 64 КБ в секунду |
| разбор на строки + SGR (`vte`) | 5000 проходов | ~1–3 мс/с CPU — ничто |
| аллокации `Line{spans}` | 5000–15000/с | ~5–15 мс/с — терпимо |
| запись в лог-файл **построчно** | 5000 синхронных write | **~100 мс/с = 10% цикла**; ×4 задачи = 40% |
| **публикация снимка** с кольцом 2000 строк | 2000 × ~120 Б = **240 КБ** на снимок | при 20 Гц × 3 окна = **14 МБ/с** через границу wasm и по WebSocket |

Первые три строки — не проблема. Четвёртая лечится буфером. **Пятая —
стена.** И она не в Модели 2 как таковой: она в контракте «снимок целиком
толкает гость». Гость обязан каждый раз пересобрать и отдать все 2000 строк,
потому что виртуализация у хоста означает, что у хоста лежат все строки.

**Что я пробовал придумать сам, прежде чем просить у хоста узел.**

- *(а) Публиковать только видимое окно списка* — не выходит: гость не знает
  позицию прокрутки, а если знает (событие `scrolled`), то при быстрой
  прокрутке получается круговой обмен с задержкой кадра, список «пустеет».
- *(б) Публиковать 10 Гц и только для видимой вкладки* — снижает до 2.4 МБ/с
  на окно. Всё ещё много, и всё ещё гость таскает 240 КБ через линейную
  память на каждый кадр.
- *(в) Дельты: `ui.publish-delta(view, key, Append(rows))`* — честно решает
  трафик (5000 строк/с × 120 Б = 600 КБ/с, один раз, без умножения на кадры и
  окна, если хост сам раздаёт дельту всем представлениям одного узла). Цена:
  у хоста появляется состояние узла и вопрос «с чем синхронизировать после
  reconnect».
- *(г) `ui.text-sink(view, key, cap_lines) -> output-stream`*: гость **сплайсит
  байты из процесса прямо в узел**, они вообще не заходят в память гостя;
  ANSI разбирает хост — **у него уже есть терминальный движок**
  (`research/terminal-engine`); `set-filter(key, substr)`, `set-paused`,
  `clear` — три вызова; «сколько строк потеряно» хост считает сам.

**Беру (г) как основной путь и (в) как общий механизм.** Обоснование против
«скопировать чужое»: VSCode решает это выводом в терминал/Output-канал,
который рисует его собственный xterm.js, — то есть тем же приёмом; мы просто
называем это узлом. Наш вариант проще их Output-канала тем, что не заводит
отдельную подсистему: это один узел и один поток.

**Требование 2 задачи «раскраска ANSI своим парсером SGR»** при этом
формально не выполняется — красит хост. Считаю это **улучшением, а не
потерей**: свой парсер в госте означает 400 КБ/с через границу и 240 КБ на
кадр. Если требование настаивает на своём парсере, выполнимо — но с потолком
~200 строк/с или без панельного скроллбэка (см. таблицу).

**Задачи.** На каждый запуск: `stdout`-читатель, `stderr`-читатель,
`waiter`; общие: `graph_driver` (по одному на запущенный граф), `watch`,
`stdin_pump` (по требованию), SDK-шные. 4 параллельных задачи + watch = **15
задач**. Дёшево.

**Владение.** Запуски — рантайма (запуск виден в обоих окнах, отмена из
любого). Представления держат: активную вкладку, строку фильтра, паузу,
выбранный узел дерева. Требование 7 «вывод не дублируется в памяти» —
выполняется по построению: кольцо одно на запуск (или вовсе у хоста, при
варианте (г)).

### 4.2. Код

```rust
// runner. Крейты: vte (парсер ANSI из alacritty, чистый Rust — если красим
// сами), serde_json (история, избранное), globset (watch), futures.
// Топологическую сортировку пишу руками — 30 строк, petgraph не нужен.

struct Runtime {
    runs: HashMap<RunId, RunState>,
    graphs: HashMap<GraphId, GraphState>,
    watches: HashMap<TaskName, Task<()>>,
    history: History,                     // durable: data/<proj>/history.json, 100 шт.
}

struct RunState {
    task: TaskName,
    proc: Rc<Process>,
    sink: TextSink,                       // узел-лог у хоста (вариант «г»)
    log: BufWriter<File>,                 // durable: logs/<run-id>.log, ≤5 МБ
    status: RunStatus,                    // Running | Ok | Failed(i32) | Cancelled
    started: SystemTime,                  // нужен wall-clock
    _tasks: Vec<Task<()>>,
}

fn start_run(m: &mut Model, task: &TaskName, cx: &Cx) -> RunId {
    let id = RunId::new();
    let env = m.merge_env(task);          // plugins.runner.env + .env проекта
    let p = Rc::new(cx.process().spawn(Spawn {
        command: m.command_for(task), cwd: m.project_root(), env,
        stdin: Pipe, stdout: Pipe, stderr: Pipe,
        process_group: true,              // ← ДОБАВЛЕНИЕ, без него `just test`
        owner: Owner::Runtime,            //   оставляет cargo/rustc сиротами
    }).unwrap());

    // Узел-лог у хоста: кольцо на 2000 строк, ANSI разбирает хост.
    let sink = cx.ui().text_sink(SinkKey::run(id), 2000);

    let mut tasks = Vec::new();
    for (stream, which) in [(p.stdout(), Which::Out), (p.stderr(), Which::Err)] {
        tasks.push(cx.spawn({ let (cx, sink) = (cx.clone(), sink.clone()); async move {
            let mut buf = vec![0u8; 64 * 1024];
            let mut logbuf = Vec::with_capacity(64 * 1024);
            loop {
                let n = match stream.read(&mut buf).await { Ok(0) | Err(_) => break, Ok(n) => n };
                // 1. в узел — байты идут мимо памяти гостя, если splice;
                //    здесь показан общий случай (мы их всё же прочитали).
                sink.write(which, &buf[..n]).await;
                // 2. в лог-файл — ЧЕРЕЗ БУФЕР. Построчная запись это 5000
                //    синхронных вызовов в секунду ≈ 10% цикла (арифметика).
                logbuf.extend_from_slice(&buf[..n]);
                if logbuf.len() >= 64 * 1024 {
                    cx.with(|m| m.rt.runs.get_mut(&id).map(|r| r.write_log(&logbuf)));
                    logbuf.clear();
                    cx.yield_now().await;      // после синхронной записи — в poll
                }
            }
            if !logbuf.is_empty() { cx.with(|m| … ) }
        }}));
    }
    tasks.push(cx.spawn({ let (p, cx) = (p.clone(), cx.clone()); async move {
        let st = p.wait().await;
        cx.with(|m| m.rt.finish(id, st, &cx));   // статус, история, граф
    }}));
    …
    id
}

// ── отмена: SIGTERM группе → 3 с → SIGKILL, вывод дочитывается ─────────
fn cancel_run(m: &mut Model, id: RunId, cx: &Cx) {
    let Some(r) = m.rt.runs.get_mut(&id) else { return };
    r.status = RunStatus::Cancelling;          // честный статус с этой секунды
    let (p, cx2) = (r.proc.clone(), cx.clone());
    // Жнец отдельной задачей: Drop синхронен, «подожди 3 с» в нём невозможно.
    cx.spawn_detached("kill", async move {
        let _ = p.kill(Signal::Term, /*group=*/ true).await;
        match cx2.race(p.wait(), cx2.sleep(Duration::from_secs(3))).await {
            Ok(_) => {}
            Err(_) => { let _ = p.kill(Signal::Kill, true).await; }
        }
        // Читатели stdout/stderr НЕ отменяем — пусть дочитают хвост до EOF,
        // иначе последние 200 строк («почему упало») пропадут.
        cx2.with(|m| m.rt.mark_cancelled(id));
    });
}

// ── граф: топология + параллельность + остановка ветки ─────────────────
async fn drive_graph(cx: Cx, g: GraphId) {
    loop {
        let ready: Vec<TaskName> = cx.with(|m| m.rt.graphs[&g].ready_now());
        if ready.is_empty() && cx.with(|m| m.rt.graphs[&g].idle()) { break }
        for t in ready { cx.with(|m| { let id = start_run(m, &t, &cx);
                                       m.rt.graphs.get_mut(&g).unwrap().bind(t, id) }); }
        let done = cx.with(|m| m.rt.graphs[&g].completion()).next().await;  // channel
        if let Some((t, RunStatus::Failed(_))) = done {
            // Остановка всей ветки: отменяем ТОЛЬКО потомков, братья доживают.
            let victims = cx.with(|m| m.rt.graphs[&g].descendants(&t));
            for v in victims { cx.with(|m| m.rt.graphs.get_mut(&g).unwrap()
                                            .mark(v, RunStatus::Skipped)); }
        }
    }
}

// ── watch: дебаунс + защита от шторма ──────────────────────────────────
fn toggle_watch(m: &mut Model, task: TaskName, on: bool, cx: &Cx) {
    if !on { m.rt.watches.remove(&task); return }          // дроп = отписка
    let (globs, cx2, t2) = (m.globs_for(&task), cx.clone(), task.clone());
    m.rt.watches.insert(task, cx.spawn(async move {
        let mut w = cx2.fs_watch(&cx2.with(|m| m.project_root()), &globs,
                                 &["target/**", "node_modules/**", ".git/**"]);
        //                        ^^^ ЛОВУШКА: без исключения выходных каталогов
        //                        сборка меняет target/ → watch → сборка → вечно.
        let mut pending = false;
        loop {
            futures::select! {
                ev = w.next_batch().fuse() => { if ev.is_none() { break } pending = true }
                _ = cx2.sleep(Duration::from_millis(300)).fuse() => {
                    if pending { pending = false;
                        cx2.with(|m| { if let Some(id) = m.rt.run_of(&t2) {
                                           cancel_run(m, id, &cx2) }          // жнец
                                       m.rt.pending_restart.insert(t2.clone()) }); }
                }
            }
        }
    }));
}

// ── stdin ──────────────────────────────────────────────────────────────
async fn send_stdin(cx: &Cx, id: RunId, text: String) {
    let Some(p) = cx.with(|m| m.rt.runs.get(&id).map(|r| r.proc.clone())) else { return };
    let mut si = p.stdin();
    // НЕ blocking-write-and-flush: если процесс не читает, труба полна,
    // и блокирующая запись вешает ВЕСЬ плагин во всех окнах.
    let _ = cx.race(si.write_all(text.as_bytes()), cx.sleep(Duration::from_secs(2))).await;
}
```

### 4.3. По требованиям

| # | Вердикт | Почему |
|---|---|---|
| 1. Обнаружение (justfile/package.json/Makefile/Cargo.toml), дерево, поиск, избранное, горячие клавиши | **выполнено, с решением по клавишам** | Разбор — синхронное чтение 4 файлов, десятки килобайт, миллисекунды; делаю при `view-context` и по fs-watch. Избранное — `data/<proj-hash>/favourites.json`. Горячие клавиши: **не регистрирую динамически**. Регистрирую статически 9 слотов `runner.fav.1..9` из манифеста, а что именно они запускают — решает контекст представления в момент нажатия. Почему так: команды глобальны для плагина, а избранное — на проект; при трёх окнах на трёх проектах динамическая регистрация даёт либо гонку, либо 27 команд в палитре. Плюс динамическая метка обходит каталог i18n. |
| 2. Живой поток, 2000 строк, автопрокрутка, пауза, фильтр, ANSI, параллельные вкладки, переполнение не убивает процесс | **выполнимо ТОЛЬКО с добавлением `ui.text-sink`** (или дельт). Без него — **невыполнимо на заявленных 5000 строк/с**, деградирует до ~200 строк/с или до «200 строк в панели + полный лог файлом» | Арифметика в 4.1: 240 КБ снимка × 20 Гц × 3 окна = 14 МБ/с. Это упирается не в модель исполнения, а в контракт «снимок целиком». Оговорка по букве требования: **SGR разбирает хост**, а не плагин (обоснование в 4.1). «Переполнение не убивает процесс» — у хоста кольцо с выбрасыванием старого и счётчиком «N lines dropped»; **альтернатива (труба заполняется → процесс тормозится) формально тоже не убивает, но делает плагин дросселем на сборке** — это хуже. |
| 3. Граф, топология, параллельность, остановка ветки, «перезапустить упавшие», SIGTERM→SIGKILL, честный `cancelled` | **выполнено, с добавлением** | Добавление: **`process_group` при spawn и `kill(sig, group=true)`**. Без него `just test` → `cargo` → `rustc`: убиваем `just`, а `rustc` съедает ядра дальше. **Общее** — на это наступают все. Честный `cancelled` — статус ставится в момент решения человека, не по коду выхода (143 неотличим от «упало по SIGTERM извне»). |
| 4. Переменные из настроек и `.env`, ввод в stdin | **выполнено** | `.env` разбираю сам (20 строк; `dotenvy` тянет лишнее). **`.env` — это секреты**: значения не попадают в снимок никогда, в панели показываю только имена. stdin — `check-write`/async, с дедлайном (код). |
| 5. Watch по glob, дебаунс 300 мс, выключение панели выключает watch | **выполнено, с оговоркой** | «Выключение панели выключает watch» противоречит духу задачи 3, но здесь так и надо — это **UI-функция**, владелец — представление. Оговорка: без исключения выходных каталогов получается вечный цикл пересборки; список исключений обязан быть в умолчаниях. `globset` для сопоставления. |
| 6. История 100 запусков, таблица с сортировкой, сохранённый вывод ≤5 МБ, удаление старых | **выполнено, с добавлением** | Добавление — **`wasi:clocks/wall-clock`**: монотонных часов недостаточно для «вчера в 14:32». Ротация: при превышении 5 МБ дописываю маркер «truncated» и перестаю писать (обрезать середину дороже, чем сказать правду). Сортировка — узел `table` умеет сама. |
| 7. Два окна, вывод не дублируется, отмена из любого | **выполнено** | Запуски в рантайме, кольцо одно (или у хоста). Представление хранит только вкладку/фильтр/паузу. Пауза и фильтр — **per-view**: `sink.set_filter(view, key, substr)` должен уметь разные фильтры на одном узле в разных окнах. Если узел-лог этого не умеет — фильтр становится общим на все окна; это заметная, но терпимая потеря. |

### 4.4. Где автор ошибётся молча

1. **Построчная запись лога.** 10% цикла на задачу, 40% на четырёх. Плагин
   не падает, сторож молчит (он возвращается в poll), просто всё вязнет. И
   это ещё «хороший» случай: на медленном диске — жёсткий порог.
2. **`blocking-write-and-flush` в stdin.** Интерактивный скрипт не читает —
   весь плагин мёртв во всех окнах до конца процесса. Самый прямой способ
   получить «панель не отвечает».
3. **Публикация на каждое изменение кольца.** 5000 публикаций в секунду по
   240 КБ. Сторож молчит — гость здоров. Умирает отрисовка и WebSocket. Ровно
   та слепая зона, ради которой нужен губернатор трафика.
4. **Watch на `target/`.** Бесконечная пересборка; выглядит как «раннер сошёл
   с ума», хотя формально всё работает как написано.
5. **Отмена читателей вместе с процессом.** Дропнул `RunState` целиком —
   потерял последние 200 строк, то есть ровно причину падения.
6. **Память не возвращается.** Линейная память wasm **не сжимается**. Один
   запуск с длинными строками раздул кучу до 50 МБ — она такой и останется до
   конца жизни плагина, и следующий всплеск упрётся в `StoreLimits` 64 МБ и
   даст trap. Это цена «плагин живёт вечно»; в модели с короткими вызовами
   куча периодически сбрасывалась бы вместе с инстанцией.

### 4.5. Что увидит человек

- **5000 строк/с, три окна, без добавления и без коалесинга**: вывод
  идёт, но окна дёргаются, прокрутка рывками, загрузка CPU на стороне
  отрисовки под потолок, демон шлёт мегабайты. **Сторож не срабатывает** —
  плагин «здоров». Диагноз человек поставит неверный («молф тормозит»).
  С губернатором трафика — в панели строка «runner: вывод ограничен, 41 200
  строк отброшено».
- **Зависший процесс** (`npm install` без сети): вывод молчит, вкладка живая,
  всё остальное работает; кнопка «Отмена» отвечает мгновенно.
- **Отмена**: статус «Cancelling» ровно 3 с, вывод дочитывается, потом
  честный `cancelled`; с `process_group` — сироты не остаются, без него
  `rustc` продолжает жрать ядра, а человек этого не видит нигде.
- **Плагин упал**: **все запущенные процессы убиты** (они в сторе). История
  и избранное на диске целы, лог-файлы целы, панель после перезапуска
  показывает историю и «run interrupted». Это заметно хуже, чем в задаче 3,
  где агенты живут в сессиях демона. Отсюда правило: **что должно пережить
  плагин — запускай сессией, а не процессом плагина**. Кнопка «в терминал»
  из требования 2 — не просто удобство, а стратегия выживания.
- **Сторож**: жёсткий порог реалистичен на разборе гигантского `Makefile`,
  на записи 5 МБ лога одним куском и на глиняном NFS — и последнее будет
  ложным срабатыванием, если сторож не вычитает время внутри импортов.

---

## 5. Задача 5 — `docker`

### 5.1. Транспорт: чем платим

| Вариант | Что даёт | Чем платим |
|---|---|---|
| **(а) `docker` CLI процессом** | всё из коробки: `DOCKER_HOST`, контексты, TLS для `tcp://`, `ssh://`, Podman через одну настройку; `docker logs -f` уже **разделяет stdout/stderr по двум трубам** — 8-байтный мультиплекс разбирать не надо; `docker stats` уже считает CPU% | 1 процесс на поток: `events` + N вкладок логов + 1 общий `stats`. При 3 вкладках — 5 процессов, ~10–25 МБ RSS суммарно и по forк'у на каждый (арифметика, не замер). Требует наличия CLI. Формат `--format '{{json .}}'` слегка плавает между версиями |
| **(б) `net.connect-unix` + свой HTTP/1.1** | один сокет на всё, мультиплексирование в одном соединении, точные данные API (сырые счётчики, полные поля) | **Добавление к хосту** (в WASI 0.2 unix-сокетов нет — по условию `models.md`, сам не проверял). Плюс гость пишет HTTP/1.1 сам: `httparse` (~15 КБ, `no_std`) + chunked-декодер ~60 строк + 8-байтный заголовок мультиплекса логов + hijack для `exec`. `DOCKER_HOST=ssh://` не поддержан. `tcp://` с TLS упирается в стену из `measurements.md` |
| (в) `wasi:http` со схемой `unix://` | мало кода | слишком частное, чужой стандарт гнуть не хочу |

**Беру (а) как основной путь.** Ключевой довод: дорогая часть задачи — это
`DOCKER_HOST`, контексты, TLS и ssh, а CLI отдаёт их даром. Мой собственный
HTTP-клиент в госте решал бы простую часть и проваливал сложную. Плюс
требование 3 («exec -it через сессию molf») всё равно требует CLI на машине.
`(б)` предлагаю как **общее** добавление (docker, podman, systemd, LSP по
сокету, любой локальный демон) с оговоркой: даже с ним я бы оставил CLI
умолчанием, а сокет включал настройкой для тех, кому нужны сырые метрики.

### 5.2. Раскладка

**Задачи.**

| Задача | Сколько | Заметка |
|---|---|---|
| `events` | 1 | `docker events --format '{{json .}}'`; перезапуск с backoff |
| `logs` | 1 на **вкладку логов** (ключ — контейнер, счётчик ссылок от окон) | `docker logs -f --tail 5000` |
| `stats` | **1 на весь плагин** | `docker stats <объединение выбранных> --format '{{json .}}'`; при смене набора — перезапуск с дебаунсом 500 мс |
| `compose` | 0..N | живой вывод как в задаче 4 |
| `action` | короткие | start/stop/restart/remove |

Три окна, 12 контейнеров, 2 вкладки логов, 3 выбранных для метрик:
1 + 2 + 1 + SDK = **~6 постоянных задач**. Это меньше, чем в задаче 1.

**Общее и частное.** Сокет один → список контейнеров, состояние, метрические
кольца — **общие**. Per-view: выбранные для метрик контейнеры, активная
вкладка, строка поиска в логах, пауза. Отсюда: поток `stats` поднимается на
**объединение** выборов всех представлений, а рисуется каждому своё.

**Буферы (арифметика, не замер).**
- метрики: 5 минут × 1 Гц = 300 точек × 2 значения × 8 Б = **4,8 КБ на
  контейнер**; 12 контейнеров — 58 КБ. Кольцо `VecDeque` с фиксированной
  ёмкостью, никогда не растёт.
- логи: 5000 строк × ~120 Б = **600 КБ на вкладку** — и это ровно та же
  стена, что в задаче 4: снимок в 600 КБ нельзя толкать по кадру в три окна.
  Тот же `ui.text-sink`.

**Переживание.**
- *reconnect* — кэш снимка у хоста.
- *перезапуск плагина* — все потоки умирают вместе со стором; после старта
  поднимаются заново за один `docker ps` + переподписку на `events`. Терять
  нечего: **вся правда о контейнерах живёт в Docker, а не у нас**. Это самая
  дешёвая на восстановление из пяти задач. Единственное durable — выбор
  контейнеров для метрик per-проект (`data/selected.json`) и позиция вкладок.
- *перезапуск демона* — то же.

### 5.3. Код

```rust
// docker. Крейты: serde/serde_json (построчный JSON от --format),
// futures. HTTP-клиент НЕ нужен (вариант «а»).

struct Runtime {
    engine: Engine,                       // разобранный DOCKER_HOST/контекст
    containers: BTreeMap<CtId, Container>,// общее
    metrics: HashMap<CtId, Ring>,         // общее: 300 точек, фикс. ёмкость
    logs: HashMap<CtId, LogTab>,          // общее по контейнеру, refs от окон
    events: Option<Task<()>>,
    stats: Option<Task<()>>,
    stats_want: HashSet<CtId>,            // объединение выборов всех views
    stats_debounce: Option<Task<()>>,
}
struct ViewState { selected: HashSet<CtId>, tab: Tab, search: String, paused: bool }

// ── /events: долгоживущий поток, переподключение с backoff ─────────────
fn spawn_events(m: &mut Model, cx: &Cx) {
    let cx2 = cx.clone();
    m.rt.events = Some(cx.spawn(async move {
        let mut backoff = Duration::from_secs(1);
        loop {
            let p = cx2.process().spawn(Spawn {
                command: docker(&cx2, &["events", "--format", "{{json .}}"]),
                stdout: Pipe, stderr: Pipe, process_group: true,
                owner: Owner::Runtime, ..Default::default() });
            match p {
                Ok(p) => {
                    cx2.with(|m| m.rt.set_online(true));
                    backoff = Duration::from_secs(1);
                    let mut lines = LineReader::new(p.stdout(), 64 * 1024);
                    while let Some(line) = lines.next().await {
                        match serde_json::from_slice::<DockerEvent>(&line) {
                            Ok(ev) => cx2.with(|m| m.rt.apply_event(ev)),
                            // Чужой формат меняется между версиями. Молча
                            // пропускаем строку, но считаем — иначе разница
                            // версий выглядит как «панель не обновляется».
                            Err(_) => cx2.with(|m| m.rt.bad_lines += 1),
                        }
                    }
                    let _ = p.wait().await;
                }
                Err(e) => cx2.with(|m| m.rt.note(e)),
            }
            cx2.with(|m| m.rt.set_online(false));
            // ЛОВУШКА: если docker не установлен, процесс падает мгновенно.
            // Без backoff — спавн процесса в бесконечном цикле: сторож этого
            // НЕ ловит (гость возвращается в poll), но машина ложится.
            cx2.sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(30));
        }
    }));
}

// ── метрики: ОДИН поток на объединение, дебаунс на смену набора ────────
fn want_metrics(m: &mut Model, view: ViewId, set: HashSet<CtId>, cx: &Cx) {
    m.views.get_mut(&view).unwrap().selected = set;
    let union: HashSet<CtId> = m.views.values().flat_map(|v| v.selected.iter().cloned()).collect();
    if union == m.rt.stats_want { return }
    m.rt.stats_want = union;
    // Человек тыкает галочки — без дебаунса перезапускаем процесс на каждый
    // клик: 6 процессов за секунду и мигающие графики.
    let cx2 = cx.clone();
    m.rt.stats_debounce = Some(cx.spawn(async move {
        cx2.sleep(Duration::from_millis(500)).await;
        cx2.with(|m| restart_stats(m, &cx2));
    }));
}

fn restart_stats(m: &mut Model, cx: &Cx) {
    m.rt.stats = None;                                    // дроп = kill процесса
    m.rt.metrics.retain(|id, _| m.rt.stats_want.contains(id));   // кольца не копим
    if m.rt.stats_want.is_empty() { return }
    let (ids, cx2) = (m.rt.stats_want.iter().cloned().collect::<Vec<_>>(), cx.clone());
    m.rt.stats = Some(cx.spawn(async move {
        let mut args = vec!["stats".into(), "--format".into(), "{{json .}}".into()];
        args.extend(ids.iter().map(|i| i.0.clone()));
        let Ok(p) = cx2.process().spawn(Spawn { command: docker(&cx2, &args),
            stdout: Pipe, process_group: true, owner: Owner::Runtime, ..Default::default() })
            else { return };
        let mut lines = LineReader::new(p.stdout(), 64 * 1024);
        while let Some(l) = lines.next().await {
            if let Ok(s) = serde_json::from_slice::<Stats>(&l) {
                cx2.with(|m| m.rt.metrics.entry(s.id).or_insert_with(|| Ring::new(300))
                                          .push(s.cpu_pct, s.mem_bytes));
            }
        }
    }));
}

// ── логи: вкладка на контейнер, счётчик ссылок от окон ─────────────────
fn log_attach(m: &mut Model, view: ViewId, id: CtId, cx: &Cx) {
    let tab = m.rt.logs.entry(id.clone()).or_insert_with(|| {
        let sink = cx.ui().text_sink(SinkKey::logs(&id), 5000);   // кольцо у хоста
        let (cx2, id2, sink2) = (cx.clone(), id.clone(), sink.clone());
        LogTab { refs: 0, sink, task: cx.spawn(async move {
            let Ok(p) = cx2.process().spawn(Spawn {
                command: docker(&cx2, &["logs", "-f", "--tail", "5000", &id2.0]),
                stdout: Pipe, stderr: Pipe, process_group: true,
                owner: Owner::Runtime, ..Default::default() }) else { return };
            // CLI сам демультиплексирует: контейнерный stdout → stdout,
            // stderr → stderr. 8-байтный заголовок Docker разбирать не надо.
            let a = cx2.spawn(splice(p.stdout(), sink2.clone(), Which::Out));
            let b = cx2.spawn(splice(p.stderr(), sink2, Which::Err));
            let _ = p.wait().await; drop((a, b));
        })}
    });
    tab.refs += 1;
}

fn log_detach(m: &mut Model, id: &CtId) {
    if let Some(t) = m.rt.logs.get_mut(id) {
        t.refs -= 1;
        if t.refs == 0 { m.rt.logs.remove(id); }   // дроп: процесс, поток, узел
    }
}

// ── закрытие последней панели гасит ВСЁ (требование 7) ─────────────────
fn on_view_closed(m: &mut Model, view: ViewId, cx: &Cx) {
    for id in m.views.remove(&view).map(|v| v.open_logs).unwrap_or_default() {
        log_detach(m, &id);
    }
    if m.views.is_empty() {
        // ЛОВУШКА: «плагин всегда жив» значит, что забытые здесь процессы
        // живут до перезапуска демона. В модели «мёртв между вызовами»
        // они умирали сами. Тут — только руками.
        m.rt.events = None;
        m.rt.stats = None;
        m.rt.stats_want.clear();
        m.rt.logs.clear();
        m.rt.metrics.clear();
    } else {
        want_metrics_recompute(m, cx);
    }
}

// ── график без узла-графика ────────────────────────────────────────────
fn sparkline(ring: &Ring, width: usize) -> String {
    const B: [char; 8] = ['▁','▂','▃','▄','▅','▆','▇','█'];
    let (lo, hi) = ring.bounds();                       // окно 5 минут
    ring.sample(width).map(|v| {
        let k = if hi > lo { ((v - lo) / (hi - lo) * 7.0) as usize } else { 0 };
        B[k.min(7)]
    }).collect()
}
// В снимок уходит узел `mono` с 60 символами. Ноль добавлений к хосту,
// ~0 байт трафика. Узел `sparkline` был бы лучше (сглаживание, точная
// высота, подсказка при наведении) — предлагаю как ОБЩЕЕ добавление
// малой цены, но ставить блокером задачу не стал бы.
```

### 5.4. По требованиям

| # | Вердикт | Почему |
|---|---|---|
| 1. Unix-сокет `/var/run/docker.sock` | **напрямую невыполнимо; выполнено через CLI** | В WASI 0.2 unix domain socket нет (условие `models.md`; сам не проверял). Взял CLI — цена и обоснование в 5.1. Альтернатива — **добавление `net.connect-unix`**, общее, но даже с ним CLI остаётся умолчанием, потому что `DOCKER_HOST=ssh://` и TLS он закрывает бесплатно. `DOCKER_HOST`/контексты — просто переменная окружения процесса. |
| 2. Список по потоку `/events` без опроса, переподключение с backoff | **выполнено** | `docker events` — долгоживущий процесс. Если бы шли по `wasi:http`, понадобилось бы **добавление: режим «долгоживущий ответ»** — таймаут на первый байт и на простой, а не на всю жизнь запроса; потолок таймаутов из манифеста убил бы шестичасовой поток. Через CLI этой проблемы нет вовсе — ещё один довод за (а). |
| 3. start/stop/restart/remove, `exec -it sh` сессией, «показать сессию» | **выполнено** | Действия — разовые `process.run`. `exec` — `sessions.create(cwd, "docker exec -it <id> sh", name)` + `window.reveal(view, session)` (то же добавление, что в задаче 3: reveal обязан знать представление). Подтверждение на `remove` — двухшаговое состояние per-view. |
| 4. Потоковые логи, 5000 строк, мультиплекс, поиск, пауза, «с начала» | **выполнено, с двумя оговорками** | (1) 8-байтный заголовок разбирать не надо — CLI отдаёт две трубы (это плюс варианта (а)). (2) 5000 строк в панели — **та же стена, что в задаче 4**: без `ui.text-sink`/дельт держать и толкать 600 КБ на вкладку нельзя. «С начала» — перезапуск процесса без `--tail`; для контейнера с гигабайтом логов ставлю потолок и предупреждение. |
| 5. Метрики графиком, окно 5 минут, данные не растут | **выполнено, с оговоркой** | Графика нет в словаре → рисую блоками `▁▂▃` в узле `mono` (код выше): ноль добавлений, выглядит уместно в терминальном воркспейсе, зависит от шрифта. Узел `sparkline` предлагаю как **общее** добавление малой цены. Данные не растут: кольцо фиксированной ёмкости 300 + `retain` при смене выбора. |
| 6. Compose: найти файл, `up -d`/`down`/`logs` с живым выводом | **выполнено** | Поиск файла в корне проекта контекста — preopen проекта. Живой вывод — тот же `text-sink`. |
| 7. Три окна одно и то же, метрики per-view, закрытие последней панели гасит потоки, смена `DOCKER_HOST` переподключает | **выполнено** | Общее — список и кольца; per-view — выбор, вкладка, поиск. Гашение — явный код в `on_view_closed` (см. ловушку). Смена `DOCKER_HOST` в конфиге: `m.rt = Runtime::new(engine)` — дроп всего и заново, один оборот цикла. |

### 5.5. Где автор ошибётся молча

1. **Не погасит потоки при закрытии последней панели.** В Модели 2 плагин
   жив, значит `docker events`, `docker stats` и три `docker logs -f`
   останутся до перезапуска демона. Человек закрыл панель неделю назад — пять
   процессов всё ещё крутятся. Это **прямая цена «плагин всегда жив»**, и
   единственное лекарство — дисциплина: у каждого потока счётчик ссылок.
2. **Перезапуск процесса без backoff.** `docker` не установлен → процесс
   падает за 3 мс → цикл спавнит его снова. Тысячи fork в секунду. Сторож
   молчит: гость возвращается в poll. Это опять слепая зона, ловит только
   губернатор CPU/процессов.
3. **`stats` на каждое представление.** Три окна выбрали пересекающиеся
   наборы — три процесса `docker stats`, тройные данные, тройной CPU у
   демона Docker. Нужно объединение.
4. **Кольцо метрик, которое не чистится при снятии галочки.** `HashMap` тихо
   растёт на каждый когда-либо выбранный контейнер. 4,8 КБ × сотни за месяц —
   не катастрофа, но это ровно тот «ратчет» линейной памяти, который в
   вечноживущей инстанции не отдаётся обратно.
5. **Строка JSON, разобранная `unwrap`'ом.** Другая версия Docker → другое
   поле → паника → **trap → смерть всего плагина**, включая логи и compose.

### 5.6. Что увидит человек

- **Docker-демон завис** (сокет принимает, не отвечает): `events` молчит,
  список не обновляется, метрики замирают. Панель живая. Чтобы это было
  видно, нужен таймер простоя: «no events for 2 min» — иначе человек будет
  смотреть на устаревший список и верить ему.
- **Сеть отвалилась** (`DOCKER_HOST=tcp://`): процесс `events` завершится,
  backoff 1→2→…→30 с, в панели «disconnected, retrying in 8s». Никакого
  спама.
- **Отмена** (закрыли последнюю панель): пять процессов умирают за оборот
  цикла — но **только если написан код из `on_view_closed`**.
- **Плагин упал**: все потоки и вкладки исчезли; после перезапуска один
  `docker ps` + переподписка — и через секунду всё на месте. Это **самая
  устойчивая к падению** из пяти задач, потому что состояние живёт в Docker.
- **Сторож**: реальных кандидатов на жёсткий порог тут нет — все задачи
  ждут потоки. Кандидат на губернатор CPU — цикл перезапуска без backoff.

---

## 6. Общая оценка Модели 2 на пяти задачах

### 6.1. Сводка 35 требований

| Задача | Выполнено | С оговоркой | Требует добавления | Невыполнимо |
|---|---|---|---|---|
| 1. lsp-diag | 5 | 2 (нет буферов → `didChangeWatchedFiles`; диагностики не durable) | `download.resume`, редиректы в allowlist | — |
| 2. gh-prs | 6 | 1 (ETag не работает для GraphQL) | `wall-clock` | — |
| 3. swarm | 5 | 2 (нет drag; переживает очередь, не агентов) | `reveal(view,…)`, потолок частоты `screen-tail` | — |
| 4. runner | 5 | 2 (SGR красит хост; watch — владелец представление) | **`ui.text-sink`**, `process_group`, `wall-clock` | треб. 2 на 5000 строк/с **без** `text-sink` |
| 5. docker | 5 | 2 (транспорт CLI; график блоками) | `text-sink`; опц. `net.connect-unix`, `sparkline` | треб. 1 «через unix-сокет» буквально |

Итого невыполнимого в самой модели исполнения — **ноль**. Оба «невыполнимо»
— это ограничения соседних контрактов: словаря UI («снимок целиком») и WASI
0.2 (нет unix-сокетов). Модель 2 их не создаёт и не чинит.

### 6.2. Что легко

- **Жизнь между вызовами.** Задачи 1, 3, 5 без неё не пишутся честно, а с
  ней пишутся в лоб: процесс лежит в поле структуры, поток лежит в задаче.
  Требование задачи 3 «закрытие панели ничего не останавливает» стоит **ноль
  строк**.
- **Много одновременных ожиданий за копейки.** Худшая из пяти задач держит
  ~15 задач; типовая — 6–12. Futures в килобайтах, `poll` с 15 pollable —
  ничто. Модель не ломается от количества.
- **Обычный async-Rust.** Автор пишет то же, что писал бы под tokio; `wstd`
  и любой p2-крейт работают как есть. Ни рабочих инстанций с обменом
  сообщениями (Модель 1б), ни реентерабельности (Модель 3).
- **Отмена дропом хендла** — когда отменяется чистое ожидание.
- **Разделение «общее / per-view»** ложится буквально: общая структура плюс
  `HashMap<ViewId, …>`. Три окна нигде не потребовали особой конструкции.

### 6.3. Что через боль

- **Один поток, никакой вытесняемости.** Синхронное чтение 3000 файлов
  (задача 1), разбор 5 МБ YAML (задача 3), построчная запись лога (задача 4),
  сериализация снимка — каждое останавливает **все окна всех представлений**
  этого плагина. Автор будет наступать на это регулярно, и симптом всегда
  один и тот же: «панель подтормаживает».
- **Плавное завершение не бывает в `Drop`.** Жнецы в задачах 1, 3, 4, 5.
  Жнец, случайно отменённый вместе с отменяемой задачей, — молчаливая утечка
  процесса/сессии.
- **Публикация становится проблемой гостя.** Коалесинг, грязные
  представления, пропуск скрытых, потолок частоты — всё это обязано жить в
  SDK. Иначе первый же плагин с потоком вывода расплавит три окна, и сторож
  по задержке этого не увидит.
- **Владелец и правило смерти у каждого ресурса.** Пока плагин жил от вызова
  до вызова, забытый ресурс умирал сам. Теперь забытый ресурс живёт вечно.
- **Куча wasm не сжимается.** Вечная инстанция + всплеск на 50 МБ = 64 МБ
  `StoreLimits` навсегда заняты, следующий всплеск — trap.
- **Радиус поражения одной паники.** `panic = "abort"` под wasm (не проверял
  для нашей сборки) означает, что SDK не может изолировать задачу: `unwrap`
  на чужом JSON от новой версии Docker убивает шестичасовую очередь агентов.
  В Модели 1 с рабочими инстанциями умер бы один рабочий.

### 6.4. Что модель не чинит (и это надо признать вслух)

1. **Снимок целиком × высокая частота.** Задачи 4 и 5 упираются в границу
   wasm и в WebSocket, а не в исполнение. Нужен `ui.text-sink` или дельты.
   **Это блокер, а не улучшение**: без него два плагина из пяти работают на
   порядок ниже заявленного.
2. **Сторож меряет не то.** «Не возвращался в poll» ловит один класс
   поломок из трёх. Горячий холостой ход и потоп на выходе для него
   невидимы, а время внутри импорта он приписывает гостю и будет давать
   ложные срабатывания на медленном диске. Нужны **три** прибора: задержка,
   доля CPU, трафик/процессы в секунду.
3. **`pending` после перезапуска.** Повтор действий недопустим (двойной
   merge, двойной `worktree add`). Повторять только контекст.
4. **Обязанность хоста кэшировать снимок.** Прямое следствие «гость толкает»:
   без кэша reconnect даёт пустую панель, а зависший гость — навсегда пустую.

### 6.5. Сколько понятий держать в голове

Восемь, и все восемь — новые для человека, который «просто писал плагин»:

1. задача и хендл; **дроп = отмена** (и `cx.spawn(...)` без присваивания —
   это уже отмена);
2. общее состояние через `cx.with`, и запрет `borrow` через `await`;
3. три времени жизни состояния (durable / live / per-view) — и ответ на
   вопрос «что будет при перезапуске плагина» для каждого поля;
4. владелец и правило смерти у каждого ресурса хоста (рантайм или
   представление; счётчик ссылок; таймер гашения);
5. жнец для плавного завершения;
6. потолки буферов и обратное давление на каждом потоке;
7. коалесинг публикаций (если SDK не спрятал);
8. «не блокируй цикл» — включая синхронный файловый ввод-вывод и большие
   разборы.

Для сравнения: в Модели 1 с дисциплиной коротких обработчиков понятий
примерно четыре, но задачи 3 и 5 в ней честно не пишутся без рабочих
инстанций — а это плюс ещё три понятия (инстанция, сообщения, потолки) и
отсутствие общей памяти. В Модели 3 к восьми добавляется девятое, самое
злое, — реентерабельность.

### 6.6. Вывод

**На этих пяти задачах Модель 2 — лучший из трёх вариантов, но только при
трёх условиях, и без них она хуже сегодняшней.**

- **Цикл, публикацию, жнецов и правила владения прячет SDK.** Если это
  оставить автору, средний плагин будет содержать три из шести ловушек,
  перечисленных выше, и все они молчаливые.
- **У хоста появляется узел-лог (`ui.text-sink`) или дельты.** Иначе две
  задачи из пяти не выполняются по существу.
- **Сторож становится тремя приборами**, а не одним, и вычитает время,
  проведённое внутри импортов.

Что модель даёт взамен: **плагин перестаёт быть мёртвым между вызовами** —
ровно то, чего хотел владелец, — и делает это без рабочих инстанций, без
обмена сообщениями с самим собой и без реентерабельности. Задача 3
(оркестратор, который обязан пережить закрытие всех панелей) в ней пишется
буквально в лоб; в Модели 1 она требует отдельной подсистемы, в Модели 3 —
фоновых задач без хендлов, то есть без отмены.

Чем платим — одной фразой: **вся тяжесть переезжает с хоста на дисциплину
автора**, и наказание за нарушение дисциплины стало коллективным (один
`unwrap` — и умирает весь плагин, а не один вызов).
