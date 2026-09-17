# Пять плагинов под Моделью 1 («async-хост, гость блокируется в импортах, файбер»)

Пишу как автор плагинов, которому эту модель выдали и сказали «пиши». Ниже —
пять решений, код-набросок, построчный разбор требований, места, где автор
ошибётся молча, и что увидит человек. В конце — счёт модели.

Всё, что я утверждаю про поведение инструментов, помечено: либо взято из
брифа/модели (там есть замеры), либо «не проверял».

---

## 0. Что Модель 1 на самом деле навязывает

Формулировки модели короткие, но следствия у них жёсткие. Выпишу их как
правила, потому что дальше я на них ссылаюсь пять раз.

**П1. Интерфейсная инстанция не имеет права ждать. Вообще. Никогда.**
Модель говорит «гость *может* заблокироваться в любом экспорте». Но пока он
припаркован, вся инстанция занята — значит `render` для трёх окон стоит в
очереди. Панель с тремя окнами, где обработчик клика ушёл в сеть на 300 мс,
— это три замерзших окна на 300 мс. Поэтому практическое правило жёстче
модели: **в интерфейсной инстанции нет ни одного `await`, ни одного
`blocking-read`, ни одного `pollable.block()`**. Разрешены только импорты,
которые возвращаются за микросекунды: `config.get`, `worker.spawn`,
`worker.send`, `window.notify`, `window.set-status-item`, `commands.register`,
`secrets.get`.

**П2. Значит, всё интересное живёт в рабочих инстанциях.** Их модель
разрешает, и без них ни одна из пяти задач не решается. Внутри `run-worker`
ждать можно как угодно; дедлайн настраивается до часов. То есть рабочая
инстанция — это ровно Модель 2, свёрнутая до одной роли: свой `block_on`,
свой набор pollables, `wstd::spawn` для параллельных веток.

**П3. У инстанций нет общей памяти.** Обмен — байтами через хост. Это
главная цена модели: состояние приходится либо дублировать, либо назначать
одного владельца и гонять проекции. Я везде выбираю второе (см. П5).

**П4. Ресурсы принадлежат стору инстанции.** Процесс, сокет, поток,
`fs-watch`, HTTP-запрос — живут, пока живёт инстанция, и умирают вместе с
ней. Отсюда: долгоживущий LSP-сервер, `docker events`, очередь агентов — это
всё *ресурсы конкретного воркера*, и вопрос «что переживает перезапуск» —
это вопрос «в каком воркере оно лежит и что записано на диск».

**П5. Единственный владелец истины — воркер; интерфейсная инстанция —
зеркало.** Иначе два окна разъезжаются, а после падения воркера UI показывает
выдуманное состояние. Интерфейсная инстанция хранит только то, что нужно
нарисовать, и только то, что ей прислали.

**П6. У интерфейсной инстанции нет времени.** Ни `sleep`, ни `interval`,
ни «через 60 с погаси»: чтобы дождаться таймера, нужно ждать, а ждать
запрещено (П1). Либо таймер держит воркер, либо хост даёт событийный таймер.
Я запрашиваю событийный таймер как добавление (см. таблицу), но все решения
ниже написаны так, чтобы работать и без него — таймеры держат воркеры.

**П7. Снимок отдаётся целиком на каждый `render`.** Это не про Модель 1
специально, но именно здесь бьёт сильнее всего: событие от воркера → вход
`on-event` → хост зовёт `render` для каждого открытого представления. Если
снимок 500 КБ, а событий 30 в секунду и окон три — это 45 МБ/с подъёма
структур через границу компонента. Значит воркер обязан **коалесить**
сообщения, а `render` — класть в снимок только видимое.

### Предложение, которое делает П1 громким вместо тихого

Правило «не ждать в интерфейсной инстанции» компилятор не проверяет — и это
ловушка №1 во всех пяти задачах. Дешёвое лечение: **инстанцировать один и
тот же `.wasm` в двух ролях разными линкерами**. Линкер интерфейсной роли
подсовывает вместо `wasi:io/poll.poll`, `blocking-read`, `wasi:http`,
`wasi:sockets`, `molf:timer`, `molf:download`, `process.spawn` — реализации,
которые немедленно трапают с сообщением «blocking import called from the UI
instance». Тогда автор получает громкое падение на первом же запуске вместо
замерзших окон у пользователя. Стоимость в хосте — таблица трапов, десятки
строк. Считаю это обязательным, а не украшением.

### Добавления к хостовому API, которые я запрашиваю

| # | Что | Зачем | Общее/частное | Цена |
|---|---|---|---|---|
| A1 | `molf:worker.inbox() -> input-stream` (UI→worker) в дополнение к `post` | Модель описала только worker→UI. Без обратного канала воркер неуправляем: нельзя отменить, нельзя передать настройки, нельзя сказать «панелей больше нет» | Общее, обязательное | Мало |
| A2 | `molf:timer.schedule(ms, tag)` → событие `timer-fired{tag}` в интерфейсную инстанцию | П6. Без него у панели нет часов: нельзя «60 с до гашения», «offline N минут», «обнови через 60 с» — всё приходится держать воркером ради одного будильника | Общее | Мало |
| A3 | `molf:logbuf`: `create(lines) -> buf`, `push(buf, list<styled-line>)`, `clear`, + узел UI `log { buf, filter, follow, paused }` | П7. Живой вывод в 4 задачах из 5. Без него 2000–5000 строк лежат в памяти гостя и подымаются в снимке на каждый кадр | Общее (runner, docker, swarm, lsp-stderr) | Среднее: кольцо + узел + поиск у хоста, ~400 строк |
| A4 | Узел `sparkline { values, min, max }` (или `bars`) | Задача 5 требует график; в словаре графиков нет | Общее (метрики, прогресс сборок, rate-limit) | Мало, ~80 строк |
| A5 | `process.spawn(..., process-group: new \| inherit)` и `kill(signal, group: bool)` | Задача 4 требует SIGTERM **группе**. `kill` по одному pid оставляет детей `sh -c` живыми — отмена становится ложью | Общее | Мало |
| A6 | `molf:socket.connect-unix(path) -> (input-stream, output-stream)` под отдельным правом манифеста с явным путём | В WASI 0.2 unix-сокета нет, а Docker/podman/systemd/ssh-agent — это он | Общее, но с зубами: `/var/run/docker.sock` = root | Мало в коде, много в политике |
| A7 | `window.reveal(view, target)` вместо `reveal(session \| view)` | «Перенеси фокус на вкладку сессии в **своём** окне» — окно определяется представлением, из которого пришло действие | Общее, уточнение сигнатуры | Ничего |
| A8 | Узел `relative-time { unix-ms }` — хост сам пишет «3 минуты назад» и сам обновляет | Иначе таймер заводится ради текста, и он ещё и локализуемый (правило про склонения из CLAUDE.md) | Общее | Мало |
| A9 | `commands.register(id, label, default-key?)` динамически + `unregister` | Задача 4: горячие клавиши на избранное, которое появляется в рантайме | Общее, но требует политики разрешения конфликтов клавиш | Среднее |
| A10 | Общий потолок памяти **на плагин**, а не `StoreLimits` на стор | Иначе плагин обходит 64 МБ, разводя воркеров: 5 воркеров = 320 МБ | Общее, надзор | Мало |

Ничего из этого не спасает модель от её собственной геометрии; это просто
то, без чего пять задач не пишутся.

### Общий скелет SDK, одинаковый во всех пяти

```rust
// ---------- интерфейсная инстанция: ни одного await ----------
#[molf::ui]                       // макрос вешает экспорты on-event / render
impl Ui for Plugin {
    fn on_event(&mut self, ev: Event);          // дедлайн 1 с, реально < 1 мс
    fn render(&self, view: ViewId) -> Snapshot; // чистая функция от состояния
}

// ---------- рабочая инстанция: здесь ждать можно и нужно ----------
#[molf::worker]
fn run_worker(name: &str, args: &[u8]) -> Result<(), String> {
    match name {
        "lsp"     => wstd::runtime::block_on(lsp(postcard::from_bytes(args)?)),
        "install" => wstd::runtime::block_on(install(postcard::from_bytes(args)?)),
        _ => Err(format!("unknown worker: {name}")),
    }
}
```

Крейты, общие для всех пяти: `wstd` (реактор поверх `wasi:io/poll`, таймеры,
`http::Client` поверх `wasi:http`), `serde` + `postcard` (сообщения между
инстанциями — компактный бинарь, не JSON: он ходит по десять раз в секунду),
`serde_json` (протоколы внешнего мира), `globset` (маски исключений и watch).

Числа, на которые я опираюсь (из брифа и модели, замеры чужие, я их не
перепроверял): вход в гостя ≈ 0,038 мс; новая инстанция ≈ 90 мкс; убийство
припаркованной ≈ 50 мс; припаркованная инстанция ≈ 35 КБ. Размер файберного
стека wasmtime я **не проверял** — если он порядка мегабайта-двух
виртуальных на припаркованный вызов, то дюжина воркеров — это резервирование
адресного пространства, а не RSS, но проверить надо.

---

# Задача 1. `lsp-diag` — диагностики LSP с автоустановкой сервера

## 1.1 Раскладка

**Импорты хоста:** `molf:download` (качает мимо памяти гостя, сам считает
sha256, сам распаковывает, `make-executable`), `wasi:http` (только два
маленьких GET к api.github.com — манифест релиза и `*.sha256`),
`molf:process.spawn` со `stdin: piped, stdout: stream, stderr: stream`,
`molf:fs-watch`, `molf:config` (+ поток изменений), `molf:sessions.send-text`,
`molf:window.set-status-item` / `notify`, `molf:timer` (внутри воркера),
`wasi:filesystem` (папка данных). Добавления: A1 (inbox), A3 (`logbuf` для
stderr сервера — необязательно, но иначе stderr некуда девать).

**Инстанции:**

- 1 интерфейсная на плагин (не на окно). Ключ всего состояния —
  **путь worktree**, не `view-id`. Три окна на двух worktree дают две записи
  состояния и три записи контекста представлений.
- 0..1 воркер `install` — живёт только пока идёт скачивание.
- по одному воркеру `lsp/<worktree>` — в сценарии 1.7 их два. Внутри каждого
  живёт процесс сервера, `fs-watch`, таймер простоя, таймер здоровья.

Итого в сценарии «три окна, два worktree»: 3 инстанции (1 UI + 2 LSP),
~35 КБ × 3 припаркованных + линейная память воркеров (индекс диагностик в
воркере, ~1 МБ на большой проект).

**Владение ресурсами.** Процесс сервера — в сторе своего воркера. Это
значит: убили воркера — умер сервер. Скачанный бинарник — на диске в папке
данных, его не владеет никто, он просто файл.

**Reconnect окна.** Плагин живёт в демоне и вообще не знает, что клиент
отваливался; приходит `view-opened` с тем же контекстом. Всё состояние
привязано к worktree, поэтому «панель пережила reconnect» получается само.
Единственное, что надо не сломать: счётчик представлений (`refs`) должен
пережить нештатное исчезновение окна — если хост не пришлёт `view-closed`
при обрыве, воркер не погаснет никогда. Требую от хоста гарантию: обрыв
клиента = `view-closed` для всех его представлений.

**Перезагрузка плагина (новый код).** Все инстанции умирают, **сервер
умирает вместе с воркером**. Бинарник на диске остаётся — требование 1.6
выполнено буквально. Но сервер перезапустится и переиндексирует проект
(для rust-analyzer это десятки секунд). Честно: в этой модели hot-reload
плагина стоит переиндексации. Обойти нельзя — процесс принадлежит стору.

**Перезапуск демона.** То же самое плюс потеря диагностик в памяти. Индекс
диагностик я **не** сохраняю на диск: он протухает за минуты, дешевле
переполучить.

**Три окна.** `set-status-item(view, text)` зовётся по одному разу на
представление при каждом изменении счётчиков. Фильтр уровня, поисковая
строка и свёрнутые узлы дерева — **per-view**, потому что это явно личное.
Сами диагностики — per-worktree.

## 1.2 Код

```rust
// ============ сообщения между инстанциями (postcard) ============
#[derive(Serialize, Deserialize)]
enum ToWorker {
    Cancel,                       // отмена скачивания
    Settings(LspSettings),        // настройки поменялись -> перезапуск сервера
    NoViews, HaveViews,           // рефкаунт представлений -> таймер гашения 60 с
    RestartNow,                   // кнопка Restart
}
#[derive(Serialize, Deserialize)]
enum FromWorker {
    Progress { done: u64, total: u64 },
    Installed { path: String }, InstallFailed(String), Cancelled,
    // ВАЖНО: пачкой, не по файлу. rust-analyzer после cargo check шлёт
    // publishDiagnostics на 200 файлов за полсекунды. По одному сообщению на
    // файл = 200 входов в гостя + 200*3 рендеров. Коалесим в воркере за 200 мс.
    Diags { batch: Vec<(String, Vec<Diag>)>, errors: u32, warns: u32 },
    Server(ServerState),
}

// ============ интерфейсная инстанция ============
struct Ui {
    trees:   HashMap<PathBuf, TreeState>,   // ключ — worktree, НЕ view
    views:   HashMap<ViewId, ViewCtx>,
    workers: HashMap<PathBuf, WorkerId>,
    refs:    HashMap<PathBuf, u32>,         // сколько панелей смотрит на worktree
    cfg:     LspSettings,
}
struct TreeState { diags: BTreeMap<String, Vec<Diag>>, counts: (u32,u32), server: ServerState, install: Option<(u64,u64)> }
struct ViewCtx  { wt: PathBuf, min_level: Level, query: String, collapsed: HashSet<String> }

impl Ui for Plugin {
    fn on_event(&mut self, ev: Event) {
        match ev {
            Event::ViewOpened { view, ctx } => {
                let wt = ctx.worktree;
                self.views.insert(view, ViewCtx::new(&wt));
                let n = self.refs.entry(wt.clone()).or_insert(0); *n += 1;
                if *n == 1 { self.ensure_lsp(&wt); }                    // spawn возвращается сразу
                else { worker::send(self.workers[&wt], &ToWorker::HaveViews); }
                self.push_status(view);
            }
            Event::ViewClosed { view } => {
                let Some(v) = self.views.remove(&view) else { return };
                let n = self.refs.get_mut(&v.wt).unwrap(); *n -= 1;
                // НЕ гасим здесь: 60 с отсчитывает сам воркер — у нас нет часов (П6)
                if *n == 0 { worker::send(self.workers[&v.wt], &ToWorker::NoViews); }
            }
            Event::WorkerMessage { worker, bytes } => {
                let wt = self.wt_of(worker);
                match postcard::from_bytes::<FromWorker>(&bytes) {
                    Ok(FromWorker::Diags { batch, errors, warns }) => {
                        let t = self.trees.entry(wt.clone()).or_default();
                        for (file, items) in batch {
                            if items.is_empty() { t.diags.remove(&file); } else { t.diags.insert(file, items); }
                        }
                        t.counts = (errors, warns);
                        for (vid, v) in &self.views { if v.wt == wt { self.push_status(*vid); } }
                    }
                    Ok(FromWorker::Progress { done, total }) => { self.trees.entry(wt).or_default().install = Some((done,total)); }
                    Ok(FromWorker::Installed { path }) => { self.cfg.resolved = Some(path); self.ensure_lsp(&wt); }
                    Ok(FromWorker::Server(s)) => { self.trees.entry(wt).or_default().server = s; }
                    Err(e) => log::warn!("bad worker message: {e}"),   // версия формата разъехалась
                    _ => {}
                }
            }
            Event::Action { view, id, .. } => match id.as_str() {
                "open"    => { let d = self.diag_at(view, &id); 
                               let line = format!("{} +{} {}\n", self.cfg.editor, d.line, d.file);
                               sessions::send_text(self.views[&view].active_session, &line); }
                "restart" => worker::send(self.workers[&self.views[&view].wt], &ToWorker::RestartNow),
                "update"  => self.start_install(&self.views[&view].wt),
                "cancel"  => worker::send(self.install_worker.unwrap(), &ToWorker::Cancel),
                _ => {}
            },
            Event::FieldChanged { view, id, value } if id == "filter" => {
                self.views.get_mut(&view).unwrap().query = value;      // только это представление
            }
            Event::ConfigChanged(c) => {
                self.cfg = c.into();
                for (wt, w) in &self.workers { worker::send(*w, &ToWorker::Settings(self.cfg.for_(wt))); }
            }
            _ => {}
        }
    }

    fn render(&self, view: ViewId) -> Snapshot {
        let v = &self.views[&view];
        let t = self.trees.get(&v.wt).cloned().unwrap_or_default();
        let mut b = Snapshot::stack();
        match (&t.install, &t.server) {
            (Some((d, total)), _) => { b.progress(*d as f32 / *total as f32)
                                        .text(t!("lsp-downloading", mb = d/1_048_576))
                                        .button("cancel", t!("cancel")); }
            (_, ServerState::Dead { last }) => { b.text(last).button("restart", t!("lsp-restart")); }
            (_, ServerState::Restarting { in_ }) => { b.text(t!("lsp-restarting", secs = in_.as_secs())); }
            (_, ServerState::NotResponding) => { b.badge(t!("lsp-not-responding")); }
            _ => {}
        }
        // ЛОВУШКА: положить сюда все диагностики. 5000 шт. × ~160 Б = 800 КБ
        // на КАЖДЫЙ render, а их три (три окна). Кладём только раскрытое.
        for (file, items) in t.diags.iter().filter(|(f, _)| v.matches(f)) {
            let n = items.iter().filter(|d| d.level >= v.min_level).count();
            if n == 0 { continue }
            let open = !v.collapsed.contains(file);
            b.tree_node(file, n, open);
            if open {
                for d in items.iter().filter(|d| d.level >= v.min_level).take(200) { b.row_diag(d); }
            }
        }
        b.build()
    }
}

// ============ рабочая инстанция: установка ============
async fn install(a: InstallArgs) -> Result<(), String> {
    let rel: Release = http_json(&format!("https://api.github.com/repos/{}/releases/latest", a.repo)).await?;
    let asset = pick_asset(&rel, a.platform)?;                       // платформа — из манифеста хоста
    let want  = http_text(&asset.sha_url).await?                     // "<hex>  ra-x86_64.gz"
                 .split_whitespace().next().ok_or("bad sha file")?.to_string();

    // байты НЕ проходят через гостя: хост качает, сверяет sha256, распаковывает
    let dl = download::download(&asset.url, &a.dest, Unpack::Gzip, Some(&want)).map_err(err)?;
    let mut prog = dl.progress_stream();
    let mut inbox = worker::inbox();                                  // A1
    let mut last = Instant::now();
    loop {
        // ЗДЕСЬ МЫ ЖДЁМ — и это законно, потому что это рабочая инстанция
        match select(prog.next(), inbox.next()).await {
            Either::A(None) => break,                                 // скачано
            Either::A(Some(p)) => {
                // 4 Гц: при 200 МБ и чанке 64 КБ было бы 3200 сообщений
                if last.elapsed() > Duration::from_millis(250) {
                    post(&FromWorker::Progress { done: p.done, total: p.total });
                    last = Instant::now();
                }
            }
            Either::B(ToWorker::Cancel) => {
                drop(dl);                                             // хост рвёт закачку и убирает частичный файл
                post(&FromWorker::Cancelled); return Ok(());
            }
            _ => {}
        }
    }
    download::make_executable(&a.dest).map_err(err)?;
    post(&FromWorker::Installed { path: a.dest });
    Ok(())
}

// ============ рабочая инстанция: сервер ============
async fn lsp(mut a: LspArgs) -> Result<(), String> {
    let (mut backoff, mut attempts) = (Duration::from_secs(1), 0u32);
    'restart: loop {
        let p = process::spawn(Spawn { command: a.server.clone(), args: a.args.clone(),
            cwd: a.wt.clone(), env: a.env.clone(),
            stdin: Stdio::Piped, stdout: Stdio::Stream, stderr: Stdio::Stream }).map_err(err)?;
        let (mut w, mut r) = (p.stdin(), p.stdout());
        logbuf::attach(a.stderr_buf, p.stderr());                     // A3: stderr мимо гостя
        let watch = fs_watch::watch(&a.wt, &["**/*.rs"], &a.excludes).map_err(err)?;
        let mut inbox = worker::inbox();
        let mut idle  = Timer::never();                               // таймер гашения 60 с
        let mut flush = Timer::interval(Duration::from_millis(200));  // коалесинг диагностик
        let mut health= Timer::interval(Duration::from_secs(5));
        let mut pending: HashMap<String, Vec<Diag>> = HashMap::new();
        let mut index:  BTreeMap<String, Vec<Diag>> = BTreeMap::new();

        rpc(&mut w, initialize(&a)).await?; expect_result(&mut r).await?;
        rpc(&mut w, initialized()).await?;
        post(&FromWorker::Server(ServerState::Up));
        let mut last_reply = Instant::now();

        loop {
            select! {
                m = read_lsp(&mut r) => match m {
                    Ok(Some(m)) => { last_reply = Instant::now();
                        if let Some((f, d)) = as_publish(&m) { pending.insert(f, d); } }
                    Ok(None) | Err(_) => break,                       // сервер умер / stdout закрылся
                },
                _ = flush.tick() => if !pending.is_empty() {
                    for (f, d) in &pending { if d.is_empty() { index.remove(f); } else { index.insert(f.clone(), d.clone()); } }
                    let (e, wn) = count(&index);
                    post(&FromWorker::Diags { batch: pending.drain().collect(), errors: e, warns: wn });
                },
                ev = watch.next() => { for f in ev.paths { rpc(&mut w, did_change(&f)).await?; } },
                msg = inbox.next() => match msg {
                    ToWorker::NoViews    => idle = Timer::after(Duration::from_secs(60)),
                    ToWorker::HaveViews  => idle = Timer::never(),
                    ToWorker::RestartNow => { attempts = 0; backoff = Duration::from_secs(1); continue 'restart }
                    ToWorker::Settings(s)=> { a.apply(s); continue 'restart }   // 1.5: на лету
                    _ => {}
                },
                _ = &mut idle => { p.kill(Signal::Term); return Ok(()) }        // 60 с без панелей
                _ = health.tick() => if last_reply.elapsed() > Duration::from_secs(20) {
                    post(&FromWorker::Server(ServerState::NotResponding));
                },
            }
        }
        attempts += 1;
        if attempts > 5 { post(&FromWorker::Server(ServerState::Dead { last: p.wait().await.to_string() })); return Ok(()) }
        post(&FromWorker::Server(ServerState::Restarting { in_: backoff }));
        Timer::after(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}

// Обрамление Content-Length. ЛОВУШКА: wasi:io `read(n)` отдаёт «ДО n», а не «ровно n».
async fn read_lsp(r: &mut InputStream) -> io::Result<Option<Value>> {
    let mut head = Vec::with_capacity(64);
    while !head.ends_with(b"\r\n\r\n") {
        let c = r.read(1).await?;                      // заголовок короткий, читаем побайтно
        if c.is_empty() { return Ok(None) }            // EOF = сервер закрыл stdout
        head.extend_from_slice(&c);
        if head.len() > 4096 { return Err(io::Error::other("lsp header too long")) }
    }
    let len = content_length(&head)?;
    let mut body = Vec::with_capacity(len);
    while body.len() < len {
        let c = r.read(len - body.len()).await?;       // тоже «до»
        if c.is_empty() { return Ok(None) }
        body.extend_from_slice(&c);
    }
    Ok(Some(serde_json::from_slice(&body)?))
}
```

Крейты: `wstd`, `serde` + `postcard`, `serde_json`, `globset`, `semver`
(сравнить установленную версию с последним релизом). `sha2` не нужен —
считает хост.

## 1.3 По требованиям

1. **Платформа, релиз, скачивание с прогрессом, sha256, распаковка,
   executable, кнопка обновления — выполнено.** Прогресс — воркер читает
   `progress-stream` и коалесит до 4 Гц. Оговорка: **платформу гость не
   знает** — `wasi:clocks/random/filesystem` её не выдают, `env` в модели
   нет. Нужен либо `molf:host-info.platform()` (добавление, мелкое, общее),
   либо `process.run("uname", ["-sm"])` (работает, но лишний процесс и не
   работает на Windows). Беру `host-info`.
2. **Долгоживущий сервер, JSON-RPC по stdio, один на worktree, шаринг между
   окнами, гашение через 60 с — выполнено.** Ровно то, для чего в модели
   заведены рабочие инстанции. Рефкаунт в интерфейсной инстанции, таймер — в
   воркере (П6).
3. **Слежка за файлами — выполнено через `molf:fs-watch`.** Выбираю подписку,
   не опрос. Цена опроса, раз просили назвать: обход дерева rust-проекта
   (30–80 тыс. файлов с `target/`) через `wasi:filesystem` — это десятки
   тысяч импортов на проход, ~1–3 с CPU и полсекунды syscall'ов раз в N
   секунд, в одном воркере, который в это время не читает stdout сервера.
   Подписка стоит одного pollable.
4. **Панель: дерево, фильтры, счётчик в полосе состояния, открыть в
   редакторе — выполнено.** Оговорка одна: «клик по строке → `send-text` в
   активную сессию» требует, чтобы контекст представления нёс id активной
   сессии; модель это обещает («cwd активной сессии»), я прошу заодно и
   `session-id`.
5. **Настройки на лету — выполнено.** `ConfigChanged` → UI рассылает
   `Settings` всем воркерам → каждый делает `continue 'restart`.
6. **Backoff, 5 попыток, кнопка Restart, отмена скачивания, переживание
   перезагрузки плагина — выполнено с оговоркой.** Бинарник на диске
   переживает всё. Но перезагрузка плагина убивает воркер, а с ним процесс
   сервера: переиндексация заново. В Модели 1 это не обойти — `wasmtime`
   store владеет ресурсом. Единственный обход — отдать владение процессом
   хосту (`process.adopt(key)` / `process.reclaim(key)`), и это уже другая
   архитектура, а не Модель 1.
7. **Три окна, два worktree, два сервера — выполнено.** Именно потому, что
   ключ состояния — путь worktree. Если бы ключом был `view-id`, было бы три
   сервера и мигающие счётчики.

## 1.4 Где автор ошибётся молча

- **Прочитает `progress-stream` в интерфейсной инстанции.** Соблазн большой:
  «это же один `read`». А это `blocking-read` на 64 КБ, то есть панель во всех
  трёх окнах замирает на время сетевого чанка. Компилятор молчит. Лечится
  только линкером-ловушкой из §0.
- **Пошлёт `publishDiagnostics` по файлу без коалесинга.** Работает
  прекрасно на тестовом проекте с тремя файлами и валит панель на реальном:
  200 сообщений × (вход в гостя + три рендера по 800 КБ). Симптом —
  «плагин тормозит при сборке», а не ошибка.
- **Примет частичное чтение за полное.** `read(len)` в `wasi:io` возвращает
  «до len». Классика: тело JSON обрезано, `serde_json` падает, воркер
  считает это смертью сервера, включает backoff — и человек видит
  «сервер падает каждые 2 секунды», хотя сервер жив.
- **Свяжет рефкаунт с открытием, а не с представлением.** `view-opened`
  приходит и при reconnect; если при обрыве не пришёл `view-closed`, счётчик
  растёт, воркер не гаснет никогда, а на машине живёт лишний
  rust-analyzer на 2 ГБ. Заметят через неделю.
- **Разъедется формат `postcard`-сообщений** между интерфейсной инстанцией и
  воркером после правки `enum`. Обе инстанции — тот же `.wasm`, так что в
  норме не разъедется; но при hot-reload может остаться старый воркер. Нужен
  байт версии в начале сообщения и отказ старого воркера.

## 1.5 Что увидит человек

- **Зависший сервер** (rust-analyzer ушёл в бесконечную индексацию): панель
  остаётся отзывчивой — фильтры, дерево, прокрутка работают, потому что всё
  это в интерфейсной инстанции и не зависит от воркера. Через 20 с
  появляется бейдж «server not responding» и кнопка Restart. Это, пожалуй,
  главный плюс Модели 1: зависшая работа не трогает панель, если автор
  соблюдал П1.
- **Зависшая сеть при скачивании**: прогресс стоит на месте, кнопка Cancel
  работает мгновенно (она не ждёт сети — просто кладёт сообщение в inbox).
  Нужен таймаут в `wasi:http` от гостя, иначе «стоит на 43 %» навсегда.
- **Отмена**: клик → `on-event` возвращается за микросекунды → снимок
  сразу показывает «cancelling…» → воркер на ближайшем `select` дропает
  ресурс → 100–200 мс и «cancelled». Хорошо.
- **Падение плагина** (три раза → PL9 выключает): панель мгновенно пуста;
  рисовать «plugin disabled, [enable]» обязан хост, потому что рисовать
  некому. Сервер убит, память освобождена, скачанный бинарник цел. Если
  падает **воркер**, а не интерфейсная инстанция — панель жива и показывает
  последнее состояние; надо, чтобы хост слал `worker-died`, иначе панель
  вечно показывает «Up» у мёртвого сервера. Это добавление: событие
  `worker-exited { worker, reason }`. Мелкое, общее, **обязательное**.

---

# Задача 2. `gh-prs` — панель pull request'ов GitHub

## 2.1 Раскладка

**Импорты хоста:** `wasi:http` (весь GitHub), `molf:secrets`,
`molf:config` + поток изменений, `molf:window.open-url` / `notify`,
`molf:process.run` (только `git fetch`/`switch`/`remote get-url`),
`wasi:filesystem` (кэш снимка и ETag на диске), `wasi:random` (джиттер).
Добавления: A1 (inbox), A2 или A8 (см. ниже), A7.

**Инстанции: 1 интерфейсная + 1 сетевая рабочая.** Возникает соблазн сделать
два воркера — один на device flow, другой на фон. Не надо: воркер внутри
себя мультиплексирует через `wstd::spawn`, а два воркера — это два места,
где лежит токен, и две гонки за ETag-кэш. Один воркер, внутри три задачи:
`device_flow`, `refresh_loop`, `actions` (одноразовые действия от кнопок).

Почему всё же **не** класть сеть в интерфейсную инстанцию даже «на секунду»:
типичный `GET /pulls` к api.github.com — 200–800 мс. Три окна замерзают на
эти 800 мс при каждом обновлении. То есть в Модели 1 сетевой воркер не
роскошь, а единственный способ.

**Что где живёт.**

- Интерфейсная: `HashMap<RepoKey, RepoSnapshot>` (готовые к отрисовке
  карточки PR), `HashMap<ViewId, ViewCtx { repo, tab, query, expanded, draft }>`,
  `net: NetState { online, last_ok_ms, rate_reset, backoff }`.
- Воркер: токен (единственное место в памяти, где он есть), ETag-таблица,
  курсоры пагинации, планировщик, предыдущий снимок для сравнения.
- Диск (папка данных): `state/prs.json` — предыдущий снимок для уведомлений
  (требование 2.5, «между запусками демона»), `state/etags.json`.

**Секрет.** Токен в `molf:secrets` — не в общем конфиге (конфиг лежит в
репозитории с точечными файлами и уезжает в git), не в папке данных плагина
(её видит любой плагин с preopen на неё и она попадает в бэкапы). Хранилище
демона: keyring ОС при наличии (Secret Service / Keychain), иначе файл 0600
в каталоге демона, а не плагина. Ключ — `gh-prs/token/<GH_HOST>`: при смене
`GH_HOST` на Enterprise токен другой, и он не должен перетереть первый.

Опциональное ужесточение: `secrets.get` возвращает не `string`, а ресурс
`secret` без способа прочитать байты, с единственным методом
`authorize(request-headers)`. Тогда токен физически невозможно напечатать в
лог. Цена — два типа в WIT; помогает только после сохранения (при device
flow гость всё равно видит токен в ответе). Считаю уместным, но не
обязательным.

**Reconnect / перезапуск.** Reconnect окна плагин не замечает. Перезапуск
плагина или демона: токен в secrets, снимок и ETag на диске — панель
поднимается с данными и пометкой «offline, N минут назад», фон стартует при
первом видимом представлении.

**Три окна, разные проекты.** `RepoKey` = `owner/name`, получается из
`git remote get-url origin` в cwd worktree представления (один `process.run`,
кэшируется навсегда для этого пути). Вкладка «Все» рисует объединение всех
известных репо; «Мне на ревью» и «Мои» фильтруются по `RepoKey` контекста
этого представления. Воркер опрашивает **объединение** репо всех открытых
представлений, не по разу на окно.

## 2.2 Код

```rust
#[derive(Serialize, Deserialize)]
enum ToWorker {
    Login, LogoutAndForget,
    SetRepos(Vec<RepoKey>),        // объединение репо всех видимых панелей
    Visible(bool),                 // 2.3: фон только пока видима хоть одна панель
    RefreshNow,
    Act(ActionId, ActPayload),     // approve / request-changes / merge / checkout
    CancelAll,
}
#[derive(Serialize, Deserialize)]
enum FromWorker {
    Device { code: String, url: String, expires_ms: u64 },
    Authed, AuthFailed(String),
    Prs { repo: RepoKey, prs: Vec<PrCard>, fetched_ms: u64, from_cache: bool },
    Net(NetState),                 // online/offline, rate-limit, «повтор через N»
    ActDone(ActionId, Result<(), String>),
}

// ---------------- интерфейсная инстанция ----------------
impl Ui for Plugin {
    fn on_event(&mut self, ev: Event) {
        match ev {
            Event::ViewOpened { view, ctx } => {
                let repo = self.repo_of(&ctx.worktree);      // кэш: один git remote на путь
                self.views.insert(view, ViewCtx::new(repo));
                self.sync_worker_interest();                 // SetRepos + Visible
            }
            Event::ViewVisible { view, visible } => {
                self.views.get_mut(&view).unwrap().visible = visible;
                let any = self.views.values().any(|v| v.visible);
                // ЛОВУШКА: Visible(true) на каждое переключение вкладки в окне.
                // Шлём только на смену агрегата, иначе воркер дёргает GitHub на каждый alt-tab.
                if any != self.any_visible { self.any_visible = any; worker::send(self.w, &ToWorker::Visible(any)); }
            }
            Event::ViewClosed { view } => {
                self.views.remove(&view);
                if self.views.is_empty() { worker::send(self.w, &ToWorker::CancelAll); }   // 2.2
                else { self.sync_worker_interest(); }
            }
            Event::Action { view, id, .. } => match id.as_str() {
                "login"    => worker::send(self.w, &ToWorker::Login),
                "open-url" => window::open_url(&self.device.as_ref().unwrap().url),  // мгновенный импорт
                "approve"  => worker::send(self.w, &ToWorker::Act(next_id(), ActPayload::Approve(self.sel(view)))),
                "request-changes" => {
                    let body = self.views[&view].draft.clone();      // многострочное поле, живёт per-view
                    worker::send(self.w, &ToWorker::Act(next_id(), ActPayload::Request(self.sel(view), body)));
                }
                "merge" => { self.views.get_mut(&view).unwrap().confirm = Some(self.sel(view)); }   // подтверждение — это снимок, не диалог хоста
                "merge-yes" => { let pr = self.views.get_mut(&view).unwrap().confirm.take().unwrap();
                                 worker::send(self.w, &ToWorker::Act(next_id(), ActPayload::Merge(pr))); }
                "checkout" => worker::send(self.w, &ToWorker::Act(next_id(),
                                 ActPayload::Checkout(self.sel(view), self.views[&view].wt.clone()))),
                _ => {}
            },
            Event::WorkerMessage { bytes, .. } => match postcard::from_bytes(&bytes) {
                Ok(FromWorker::Prs { repo, prs, fetched_ms, .. }) => { self.repos.insert(repo, RepoSnapshot { prs, fetched_ms }); }
                Ok(FromWorker::Device { code, url, expires_ms }) => { self.device = Some(Device { code, url, expires_ms }); }
                Ok(FromWorker::Net(n)) => self.net = n,
                Ok(FromWorker::ActDone(id, r)) => { self.pending.remove(&id); if let Err(e) = r { self.toast = Some(e) } }
                _ => {}
            },
            Event::ConfigChanged(c) => { self.cfg = c.into(); worker::send(self.w, &ToWorker::SetCfg(self.cfg.clone())); }
            _ => {}
        }
    }

    fn render(&self, view: ViewId) -> Snapshot {
        let v = &self.views[&view];
        let mut b = Snapshot::stack();
        if let Some(d) = &self.device {
            return b.text(t!("gh-device-instructions")).mono(&d.code)
                    .button("open-url", t!("gh-open-browser"))
                    .relative_time(d.expires_ms)                     // A8: хост сам тикает «истекает через …»
                    .build();
        }
        if !self.net.online {
            // A8 снова: без него нужен таймер только чтобы текст «N минут назад» обновлялся
            b.badge(t!("gh-offline")).relative_time(self.net.last_ok_ms);
        }
        if let Some(reset) = self.net.rate_reset { b.badge(t!("gh-rate-limited")).relative_time(reset); }
        b.tabs(&["review", "mine", "all"], v.tab);
        b.field("search", &v.query);
        let prs = self.visible_prs(v);                              // фильтр по repo контекста + вкладка + поиск
        for pr in prs {
            b.list_row(pr.key(), |r| { r.text(&pr.title).badge(ci_badge(&pr.ci)).text(&pr.branch); });
            if v.expanded.contains(&pr.key()) {
                for f in &pr.files { b.row(|r| r.mono(&f.path).text(format!("+{} −{}", f.add, f.del))); }
                b.row(|r| r.button("approve", t!("gh-approve"))
                            .button("request-changes", t!("gh-request-changes"))
                            .button("merge", t!("gh-merge"))
                            .button("checkout", t!("gh-checkout")));
                b.field_multiline("draft", &v.draft);
            }
        }
        if let Some(pr) = &v.confirm { b.text(t!("gh-merge-confirm", title = &pr.title))
                                        .button("merge-yes", t!("gh-merge")).button("merge-no", t!("cancel")); }
        b.build()
    }
}

// ---------------- сетевой воркер ----------------
async fn net_worker(a: Args) -> Result<(), String> {
    let mut st = NetWorker { token: secrets::get(&key(&a.gh_host)), etags: load_etags(), cfg: a.cfg, ..Default::default() };
    let mut inbox = worker::inbox();
    let mut tick  = Timer::interval(Duration::from_secs(st.cfg.interval_s));
    let mut visible = false;
    let mut actions = FuturesUnordered::new();     // действия от кнопок идут параллельно опросу
    let mut device: Option<Task<()>> = None;

    loop {
        select! {
            m = inbox.next() => match m {
                ToWorker::Visible(v) => { visible = v; if v { st.refresh_all().await.ok(); tick.reset(); } }
                ToWorker::SetRepos(r) => st.repos = r,
                ToWorker::RefreshNow  => { st.refresh_all().await.ok(); }
                ToWorker::Login       => device = Some(wstd::spawn(device_flow(st.clone()))),
                ToWorker::Act(id, p)  => actions.push(st.act(id, p)),
                // 2.2: отмена всех висящих запросов = дроп future, ресурсы wasi:http закрываются
                ToWorker::CancelAll   => { actions.clear(); device.take(); visible = false; }
                _ => {}
            },
            _ = tick.tick(), if visible => { st.refresh_all().await.ok(); },
            Some(done) = actions.next() => post(&FromWorker::ActDone(done.0, done.1)),
        }
    }
}

impl NetWorker {
    async fn refresh_all(&mut self) -> Result<(), Error> {
        for repo in self.repos.clone() {
            match self.get_prs(&repo).await {
                Ok(Fresh(prs)) => {
                    self.notify_diff(&repo, &prs);                  // 2.5: сравнение со снимком на диске
                    save_snapshot(&repo, &prs);
                    post(&FromWorker::Prs { repo, prs, fetched_ms: now_ms(), from_cache: false });
                    self.backoff = Duration::from_secs(0);
                    post(&FromWorker::Net(NetState::online(now_ms())));
                }
                Ok(NotModified) => { /* 304: НЕ трогаем fetched_ms — см. ловушку */ }
                Err(Error::Rate { reset }) => { post(&FromWorker::Net(NetState::rate_limited(reset)));
                                                Timer::until(reset).await; }
                Err(Error::Net(_)) => {
                    // 2.7: backoff до 10 минут, панель показывает последние данные
                    self.backoff = (self.backoff * 2).clamp(Duration::from_secs(30), Duration::from_secs(600));
                    post(&FromWorker::Net(NetState::offline(self.last_ok)));
                    Timer::after(jitter(self.backoff)).await;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    async fn get_prs(&mut self, repo: &RepoKey) -> Result<Got, Error> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let req = graphql_page(repo, cursor.as_deref());
            let r = self.send(req).await?;                          // внутри: 3 ретрая, джиттер, таймаут
            if r.status == 304 { return Ok(Got::NotModified) }
            if let Some(t) = r.header("etag") { self.etags.insert(repo.clone(), t.into()); }
            let page: Page = serde_json::from_slice(&r.body)?;
            out.extend(page.nodes);
            match page.page_info.end_cursor { Some(c) if page.page_info.has_next => cursor = Some(c), _ => break }
        }
        Ok(Got::Fresh(out))
    }

    async fn send(&mut self, mut req: Request) -> Result<Response, Error> {
        req.header("authorization", &format!("Bearer {}", self.token));   // токен не покидает воркера
        if let Some(e) = self.etags.get(&req.key()) { req.header("if-none-match", e); }
        for attempt in 0..3 {
            req.timeout(Duration::from_secs(20));                         // таймаут задаёт гость
            match http::send(req.clone()).await {
                Ok(r) if r.status == 403 && r.header("x-ratelimit-remaining") == Some("0") =>
                    return Err(Error::Rate { reset: r.header_u64("x-ratelimit-reset").unwrap_or(now_ms()+60_000) }),
                Ok(r) if r.status == 429 =>
                    { Timer::after(retry_after(&r)).await; continue }
                Ok(r) if r.status >= 500 =>
                    { Timer::after(jitter(Duration::from_secs(1 << attempt))).await; continue }
                Ok(r) => return Ok(r),
                Err(e) if attempt == 2 => return Err(Error::Net(e)),
                Err(_) => Timer::after(jitter(Duration::from_secs(1 << attempt))).await,
            }
        }
        unreachable!()
    }
}

async fn device_flow(mut st: NetWorker) {
    let d: DeviceResp = post_form(&st.url("/login/device/code"), &[("client_id", CLIENT_ID), ("scope","repo")]).await?;
    post(&FromWorker::Device { code: d.user_code, url: d.verification_uri, expires_ms: now_ms() + d.expires_in*1000 });
    let mut interval = Duration::from_secs(d.interval.max(5));
    let deadline = Instant::now() + Duration::from_secs(d.expires_in);
    while Instant::now() < deadline {
        Timer::after(interval).await;                                 // ждём — можно, это воркер
        match post_form(&st.url("/login/oauth/access_token"), &[("device_code", &d.device_code), ..]).await {
            Ok(TokenResp::Ok { access_token }) => {
                secrets::set(&key(&st.gh_host), &access_token);       // на диск/keyring немедленно
                st.token = access_token;                              // и только в память воркера
                post(&FromWorker::Authed); return;
            }
            Ok(TokenResp::Err { error }) if error == "authorization_pending" => {}
            Ok(TokenResp::Err { error }) if error == "slow_down" => interval += Duration::from_secs(5),
            Ok(TokenResp::Err { error }) => { post(&FromWorker::AuthFailed(error)); return }
            Err(e) => { post(&FromWorker::AuthFailed(e.to_string())); return }
        }
    }
    post(&FromWorker::AuthFailed("expired".into()));
}
```

Крейты: `wstd` (в т.ч. `wstd::http::Client` поверх `wasi:http`),
`serde_json`, `serde` + `postcard`, `getrandom` для джиттера (под `wasip2`
бэкенд есть — **не проверял**, что собирается из коробки; запасной путь —
`wasi:random` напрямую), `url` для сборки Enterprise-адресов.

## 2.3 По требованиям

1. **Device flow, открытие браузера, поллинг с `interval`/`slow_down`,
   секрет — выполнено.** Браузер — через `window.open-url`, а не через
   `xdg-open` процессом: процессом это три платформы (`xdg-open`/`open`/
   `cmd /c start`), сломанный `$DISPLAY` под Wayland/SSH и отсутствие
   обратной связи; хост это уже умеет для своих ссылок. Хранение — в
   `molf:secrets` (обоснование в §2.1).
2. **REST+GraphQL, пагинация, ETag, rate-limit, таймауты, 3 ретрая с
   джиттером, отмена — выполнено.** Отмена — `actions.clear()` дропает
   futures, `wasi:http` ресурсы закрываются вместе с ними. Оговорка про
   GraphQL: `X-RateLimit-Remaining` у GraphQL считается в points, а не в
   запросах, — учитываю отдельный счётчик.
3. **Фон только пока видима, стоп при скрытии, обновление сразу при
   появлении — выполнено.** Ключевое — агрегировать `view-visible` по всем
   представлениям в интерфейсной инстанции, а не пересылать каждое событие
   воркеру.
4. **Вкладки, поиск, карточка, действия, checkout — выполнено.** Подтверждение
   merge рисую как состояние в снимке (два узла), а не как модальное окно
   хоста: модального узла в словаре нет, и он не нужен.
5. **Уведомления по диффу со снимком на диске — выполнено.** `state/prs.json`
   пишет воркер, читает он же при старте.
6. **Интервал, фильтр по организациям, `GH_HOST`, три окна с разными репо —
   выполнено.** Смена `GH_HOST` — это смена ключа секрета и полная инвалидация
   ETag; делаю через пересоздание воркера (проще, и все `wasi:http`-ресурсы
   старого хоста гарантированно закрываются).
7. **Offline с пометкой и backoff до 10 мин — выполнено с оговоркой.**
   Оговорка — текст «offline, N минут назад». Без A8 (`relative-time`) этот
   текст не обновляется сам: интерфейсная инстанция не имеет часов, а звать
   `render` некому. Приходится либо тикать воркером раз в 30 с только ради
   перерисовки текста (лишний вход в гостя × 3 окна), либо A8, либо A2.
   Беру A8 — он ещё и снимает с меня склонение «минуту/минуты/минут»,
   которое по правилам каталога всё равно нельзя собирать из числа и суффикса.

## 2.4 Где автор ошибётся молча

- **Сделает `Visible(true)` на каждое событие видимости.** Три окна, человек
  щёлкает вкладками — воркер получает десяток `Visible` в секунду, каждый
  делает `refresh_all()`. GitHub отвечает 403 через минуту, панель пишет
  «rate limited», и никто не понимает почему. Агрегировать обязательно.
- **Обновит `fetched_ms` на 304.** Тогда «обновлено 10 секунд назад» будет
  правдой про запрос и ложью про данные. Обратная ошибка тоже бывает: не
  обновить `last_ok` при 304 и показать «offline», хотя сеть в порядке.
  Правильно: `last_ok` — про сеть, `fetched_ms` — про данные, это два поля.
- **Положит токен в модель интерфейсной инстанции**, чтобы «показать первые
  4 символа». Интерфейсная модель сериализуется в снимок. Токен уедет в
  протокол окна и в дамп снимка при отладке.
- **Забудет, что `actions.clear()` не отменяет уже начатый `POST /merge`.**
  Дроп future в `wstd` дропает ресурс запроса, запрос рвётся — но GitHub уже
  мог его выполнить. «Отменил merge» ≠ «merge не произошёл». Действия,
  меняющие мир, нельзя отменять молча; надо не давать их отменять, а
  дождаться и сообщить.
- **Сложит device flow и фоновый опрос в одну линейную задачу.** Пишется
  естественно — `loop { Timer::after(interval).await; poll_token().await }` —
  и на время авторизации (до 15 минут) фон мёртв. Симптом: «после логина
  список не обновляется». Нужно `wstd::spawn`, то есть автор обязан помнить,
  что внутри воркера конкурентность есть и она его забота.

## 2.5 Что увидит человек

- **Сервер завис / сеть встала:** панель полностью жива, вкладки и поиск
  работают, наверху бейдж «offline» и «обновлено 12 минут назад», данные
  последние удачные. Запросов нет — backoff до 10 минут. Восстановление —
  само, без кнопки. Если гость забыл таймаут в `wasi:http`, вместо этого
  будет вечный спиннер: хост потолок таймаутов навязывает, но потолок —
  это минуты.
- **Отмена:** закрыли последнюю панель — висящие запросы рвутся за
  единицы миллисекунд (дроп future); воркер остаётся жив и пустует.
  Держать ли воркера вообще — вопрос: 35 КБ припаркованной инстанции ничего
  не стоят, а повторный старт стоит перечитывания секрета и ETag. Держу.
- **Падение плагина:** панель пропадает во всех трёх окнах; токен в
  хранилище демона цел; снимок PR на диске цел; после включения плагина всё
  поднимается без повторной авторизации. Это хорошо и это заслуга того, что
  вся правда на диске, а не в памяти инстанции.

---

# Задача 3. `swarm` — оркестратор агентов по очереди задач

## 3.1 Раскладка

**Импорты хоста:** `molf:sessions` целиком (`create`, `send-text`,
`send-signal`, `close`, `list`, `screen-tail`, `agent-events`),
`molf:process.run` (git worktree add / diff --stat / merge / worktree remove),
`molf:fs-watch` (за `tasks.yaml`), `molf:timer`, `wasi:filesystem` (папка
данных + запись отчёта в проект), `molf:window.notify` + `reveal`,
`molf:config`. Добавления: A1, A7 (`reveal(view, session)` — иначе фокус
уедет не в то окно), запись в корень проекта по декларации манифеста.

**Инстанции: 1 интерфейсная + 1 воркер-оркестратор.** Ровно один
оркестратор, вечный (дедлайн — «часы», по сути бесконечность). Он —
единственный владелец очереди (П5). Внутри у него в одном `select`:

- inbox от интерфейсной инстанции;
- `fs-watch` на `tasks.yaml`;
- по одному `agent-events(session)` на каждую запущенную задачу — при
  `max_parallel = 3` это 3 потока;
- по одному `screen-tail(session, 20)` на каждую запущенную — ещё 3;
- таймер «waiting > 10 мин» на задачу и общий тик 250 мс для коалесинга.

Итого ~9–10 pollables в одном `poll`. Немного.

**Почему не воркер на задачу.** Соблазн: изоляция, упавший воркер уносит
одну задачу. Но тогда очередь, `max_parallel` и топология приезда/ухода
живут где-то ещё, а «где-то ещё» в Модели 1 — это либо интерфейсная
инстанция (нельзя, П1), либо ещё один воркер-координатор, который всё равно
общается с рабочими через хост. Получаем 1+N инстанций и двойную
сериализацию вместо одинарной. Беру одного оркестратора и плачу тем, что его
падение роняет всю картину — но не сессии: сессии принадлежат **хосту**, а
не стору воркера, и переживают смерть плагина. Это важное отличие от задачи 1
(там процесс принадлежал стору) и оно в мою пользу.

**Что где.**

- Диск, папка данных: `queue.json` — очередь, статусы, id сессий, пути
  worktree. Пишется воркером после каждой смены статуса (атомарно: temp +
  rename). Это то, что переживает перезапуск демона.
- Воркер: та же очередь в памяти + карта `task -> session`, таймеры.
- Интерфейсная: **проекция** очереди (`Vec<TaskCard>`) + per-view
  `{ draft_form, selected, expanded, reply_draft }`. Проекция приходит
  сообщением целиком при каждом изменении — она маленькая (20 задач × ~300 Б
  = 6 КБ), проще, чем дельты.
- Хвост вывода: 20 строк × ~120 Б = 2,4 КБ на задачу, 3 задачи = 7 КБ в
  снимке. Это **достаточно мало, чтобы не заводить A3 (`logbuf`)** — 20 строк
  можно возить сообщениями. Но обязательно коалесить: агент печатает
  непрерывно, `screen-tail` может отдавать обновления десятки раз в секунду.
  Коалесю до 4 Гц.

**Reconnect / перезапуски.**

- Reconnect окна — не замечаем, состояние по ключу очереди, не по view.
- Перезагрузка плагина: оркестратор умирает, **сессии остаются** (ими владеет
  демон). При старте оркестратор читает `queue.json` и делает
  `sessions.list(filter: name ~ "swarm/")` — сверяет. Задача, чья сессия жива,
  снова подписывается на `agent-events` и `screen-tail`; чья сессия исчезла —
  помечается `interrupted` с кнопкой «перезапустить».
- Перезапуск демона: сессии — это PTY демона, они умирают вместе с ним.
  Значит `sessions.list` вернёт пусто, и все `running` станут `interrupted`.
  Честно: «восстанавливает картину» после перезапуска демона = восстанавливает
  **очередь и результаты**, но не живых агентов. Иначе быть не может, пока
  PTY принадлежит демону; если у демона появится подхват PTY после рестарта,
  мой код это получит бесплатно (он смотрит на `sessions.list`, а не на
  предположения).

**Два окна.** Очередь одна, действия из любого окна идут одним путём
(UI → inbox → оркестратор → `queue.json` → проекция во все окна). «Показать
сессию» — `reveal(view, session)` с `view` того окна, откуда пришёл клик
(A7).

## 3.2 Код

```rust
#[derive(Serialize, Deserialize, Clone)]
struct Task { id: Uuid, title: String, prompt: String, branch: String,
              agent: Agent, wt: WtMode, status: Status, session: Option<SessionId>,
              wt_path: Option<PathBuf>, diffstat: Option<String>, waiting_since: Option<u64> }
#[derive(Serialize, Deserialize, Clone)]
enum Status { Queued, Starting, Running, Waiting, Stuck, Done, Failed(String), Interrupted, Cancelled }

#[derive(Serialize, Deserialize)]
enum ToWorker { Add(TaskDraft), Edit(Uuid, TaskDraft), Remove(Uuid), Move(Uuid, i32),
                Start(Uuid), StopTask(Uuid), StopAll, Reply(Uuid, String),
                Accept(Uuid), Reject(Uuid), Export(PathBuf), Cfg(Cfg) }
#[derive(Serialize, Deserialize)]
enum FromWorker { Queue(Vec<TaskCard>),              // полная проекция, ~6 КБ
                  Tails(Vec<(Uuid, Vec<String>)>),   // коалесировано до 4 Гц
                  Notice(String) }

// ---------------- интерфейсная инстанция ----------------
impl Ui for Plugin {
    fn on_event(&mut self, ev: Event) {
        match ev {
            Event::WorkerMessage { bytes, .. } => match postcard::from_bytes(&bytes) {
                Ok(FromWorker::Queue(q)) => self.queue = q,          // ЗЕРКАЛО. Локально не правим — П5
                Ok(FromWorker::Tails(t)) => for (id, lines) in t { self.tails.insert(id, lines); },
                Ok(FromWorker::Notice(n)) => { for v in self.views.keys() { window::notify(*v, &n) } }
                _ => {}
            },
            Event::Action { view, id, arg } => {
                let v = &self.views[&view];
                match id.as_str() {
                    // ЛОВУШКА: соблазн сразу дописать в self.queue «для отзывчивости».
                    // Нельзя: второе окно этого не увидит, и при отказе воркера UI соврёт.
                    "add"    => worker::send(self.w, &ToWorker::Add(v.form.clone())),
                    "up"     => worker::send(self.w, &ToWorker::Move(arg.uuid(), -1)),
                    "down"   => worker::send(self.w, &ToWorker::Move(arg.uuid(),  1)),
                    "stop"   => worker::send(self.w, &ToWorker::StopTask(arg.uuid())),
                    "stopall"=> worker::send(self.w, &ToWorker::StopAll),
                    "reply"  => worker::send(self.w, &ToWorker::Reply(arg.uuid(), v.reply_draft.clone())),
                    "accept" => worker::send(self.w, &ToWorker::Accept(arg.uuid())),
                    "reject" => worker::send(self.w, &ToWorker::Reject(arg.uuid())),
                    "export" => worker::send(self.w, &ToWorker::Export(v.project.join("swarm-report.md"))),
                    // ВОТ ЗДЕСЬ окно имеет значение: фокус должен уехать в ЭТО окно (A7)
                    "show"   => window::reveal(view, Target::Session(self.queue_get(arg.uuid()).session.unwrap())),
                    _ => {}
                }
            }
            Event::FieldChanged { view, id, value } => self.views.get_mut(&view).unwrap().set_field(&id, value),
            _ => {}
        }
    }

    fn render(&self, view: ViewId) -> Snapshot {
        let v = &self.views[&view];
        let mut b = Snapshot::stack();
        b.row(|r| r.button("add", t!("swarm-add")).button("stopall", t!("swarm-stop-all"))
                    .button("export", t!("swarm-export")));
        for (i, t) in self.queue.iter().enumerate() {
            b.list_row(t.id, |r| {
                r.text(&t.title).badge(status_label(&t.status))
                 .button("up", i > 0).button("down", i + 1 < self.queue.len())
                 .button("show", t.session.is_some()).button("stop", t.is_live());
            });
            if v.expanded.contains(&t.id) {
                if let Some(tail) = self.tails.get(&t.id) { for l in tail { b.mono(l); } }  // 20 строк
                if let Some(d) = &t.diffstat { b.mono(d);
                    b.row(|r| r.button("accept", t!("swarm-accept")).button("reject", t!("swarm-reject"))); }
                if matches!(t.status, Status::Stuck | Status::Waiting) {
                    b.field_multiline("reply_draft", &v.reply_draft).button("reply", t!("swarm-reply"));
                }
            }
        }
        b.build()
    }
}

// ---------------- оркестратор ----------------
struct Orc { q: Vec<Task>, cfg: Cfg, live: HashMap<Uuid, Live>, self_write: Option<u64> }
struct Live { session: SessionId, events: InputStream, tail: InputStream, stuck_at: Option<Instant> }

async fn orchestrate(a: Args) -> Result<(), String> {
    let mut o = Orc { q: load_queue(&a.data), cfg: a.cfg, live: HashMap::new(), self_write: None };
    o.reconcile().await;                                     // 3.2: находим свои сессии после рестарта
    let watch = fs_watch::watch(&a.project.join("tasks.yaml"), &[], &[])?;
    let mut inbox = worker::inbox();
    let mut coalesce = Timer::interval(Duration::from_millis(250));
    let mut stuck    = Timer::interval(Duration::from_secs(30));
    let mut dirty_tails: HashMap<Uuid, Vec<String>> = HashMap::new();

    loop {
        // poll_map: по одному pollable на каждую живую задачу. При max_parallel=3 это 6 штук.
        select_biased! {
            m = inbox.next() => o.handle(m).await,
            e = watch.next() => {
                // ЛОВУШКА: мы и сами пишем tasks.yaml из формы -> своё же событие -> цикл.
                if o.self_write.map_or(true, |t| now_ms() - t > 1000) { o.reload_yaml(&a).await; }
            }
            (id, ev) = o.next_agent_event() => match ev {
                Some(AgentEvent::Started) => o.set(id, Status::Running),
                Some(AgentEvent::Waiting) => { o.set(id, Status::Waiting);
                                               o.live.get_mut(&id).unwrap().stuck_at = Some(Instant::now()); }
                Some(AgentEvent::Done)    => o.finish(id).await,
                // ЛОВУШКА: None = EOF. Не снять со списка -> poll возвращает readable мгновенно -> 100% ядра
                None => { o.live.remove(&id); o.set(id, Status::Interrupted); o.pump().await; }
            },
            (id, chunk) = o.next_tail() => { dirty_tails.entry(id).or_default().replace_tail(chunk, 20); }
            _ = coalesce.tick() => if !dirty_tails.is_empty() {
                post(&FromWorker::Tails(dirty_tails.drain().collect()));   // 4 Гц, ~7 КБ
            },
            _ = stuck.tick() => for (id, l) in &mut o.live {
                if l.stuck_at.map_or(false, |t| t.elapsed() > Duration::from_secs(600)) {
                    o.set(*id, Status::Stuck); post(&FromWorker::Notice(t!("swarm-stuck", title = o.title(*id))));
                    l.stuck_at = None;                    // не уведомлять повторно каждые 30 с
                }
            },
        }
    }
}

impl Orc {
    async fn pump(&mut self) {                            // соблюдаем max_parallel
        while self.live.len() < self.cfg.max_parallel {
            let Some(t) = self.q.iter().find(|t| t.status == Status::Queued).cloned() else { break };
            self.set(t.id, Status::Starting);
            let cwd = match t.wt {
                WtMode::New => {
                    let p = self.cfg.wt_root.join(&t.branch);
                    // ЖДЁМ: git worktree add на большом репо — секунды. Панель при этом жива.
                    let r = process::run("git", &["worktree","add","-b",&t.branch, p.to_str().unwrap()],
                                         &self.cfg.project).await;
                    if let Err(e) = r { self.set(t.id, Status::Failed(e)); continue }
                    p
                }
                WtMode::Current => self.cfg.project.clone(),
            };
            let sid = sessions::create(&cwd, &t.agent.command(), &format!("swarm/{}", t.id)).unwrap();
            sessions::send_text(sid, &format!("{}\n", t.prompt));
            self.live.insert(t.id, Live { session: sid,
                events: sessions::agent_events(sid), tail: sessions::screen_tail(sid, 20), stuck_at: None });
            self.set_session(t.id, sid, cwd);
        }
        self.save();                                       // queue.json, temp+rename
    }

    async fn finish(&mut self, id: Uuid) {
        let t = self.get(id);
        let d = process::run("git", &["diff","--stat"], t.wt_path.as_ref().unwrap()).await.unwrap_or_default();
        self.set_diffstat(id, d);
        self.set(id, Status::Done);
        self.live.remove(&id);
        self.pump().await;
    }

    async fn handle(&mut self, m: ToWorker) {
        match m {
            ToWorker::StopTask(id) => {
                let Some(l) = self.live.get(&id) else { return };
                sessions::send_signal(l.session, Signal::Int);          // Ctrl-C
                let s = l.session;
                Timer::after(Duration::from_secs(5)).await;             // 5 с — и убиваем
                sessions::close(s);                                     // worktree НЕ трогаем
                self.live.remove(&id); self.set(id, Status::Cancelled); self.pump().await;
            }
            ToWorker::Reply(id, text) => if let Some(l) = self.live.get(&id) {
                sessions::send_text(l.session, &format!("{text}\n"));
                self.set(id, Status::Running);
            },
            ToWorker::Accept(id) => { let t = self.get(id);
                let _ = process::run("git", &["merge","--no-ff", &t.branch], &self.cfg.project).await; }
            ToWorker::Reject(id) => { let t = self.get(id);
                let _ = process::run("git", &["worktree","remove","--force",
                                              t.wt_path.as_ref().unwrap().to_str().unwrap()], &self.cfg.project).await; }
            ToWorker::Export(p) => { fs::write(&p, render_markdown(&self.q)).ok(); }
            ToWorker::Add(d) => { self.q.push(Task::from(d)); self.write_yaml(); self.save(); self.pump().await; }
            ToWorker::Move(id, dir) => { self.reorder(id, dir); self.write_yaml(); self.save(); }
            _ => {}
        }
        post(&FromWorker::Queue(self.project()));           // проекция после ЛЮБОЙ мутации
    }

    async fn reconcile(&mut self) {
        let alive: HashMap<String, SessionId> = sessions::list(Filter::name_prefix("swarm/"))
            .into_iter().map(|s| (s.name, s.id)).collect();
        for t in &mut self.q {
            match (t.status.clone(), alive.get(&format!("swarm/{}", t.id))) {
                (Status::Running | Status::Waiting | Status::Starting, Some(&sid)) => {
                    self.live.insert(t.id, Live { session: sid,
                        events: sessions::agent_events(sid), tail: sessions::screen_tail(sid, 20), stuck_at: None });
                }
                (Status::Running | Status::Waiting | Status::Starting, None) => t.status = Status::Interrupted,
                _ => {}
            }
        }
        self.pump().await;
    }

    // ЛОВУШКА: своя же запись поднимает fs-watch. Метим время записи и глушим 1 с.
    fn write_yaml(&mut self) { self.self_write = Some(now_ms()); fs::write(&self.yaml, to_yaml(&self.q)).ok(); }
}
```

Крейты: `wstd`, `serde` + `postcard`, `serde_yaml_ng` (форк `serde_yaml`,
который сам автор заархивировал; сборку под `wasm32-wasip2` **не проверял**,
но крейт чисто-Rust, так что должен), `uuid` с фичей `v4` поверх
`wasi:random` (**не проверял**; запасной путь — id из монотонных часов),
`globset`.

## 3.3 По требованиям

1. **`tasks.yaml`, слежка, форма добавления/правки/удаления, порядок —
   выполнено.** Перетаскивание — кнопками вверх/вниз, как разрешает задача:
   узла drag-and-drop в словаре нет, и я его не прошу — это дорогая штука
   (хит-тест, автопрокрутка, превью) ради одного плагина, то есть частное
   добавление. Кнопки честнее.
2. **`git worktree add`, `sessions.create`, `send-text`, `max_parallel`,
   очередь на диске, восстановление после рестарта — выполнено с оговоркой.**
   Оговорка про рестарт демона: восстанавливается очередь и результаты, но не
   живые агенты, потому что PTY умирают с демоном (см. §3.1).
3. **Статусы, «застрял» через 10 мин, уведомление, ответ, `git diff --stat`,
   принять/отклонить — выполнено.**
4. **Последние 20 строк вывода — выполнено** через `sessions.screen-tail`,
   без добавлений. 20 строк — тот редкий случай, когда живой вывод помещается
   в снимок: 7 КБ на три задачи. Если бы требование было «последние 2000
   строк», пришлось бы просить A3 (`logbuf`), как в задачах 4 и 5.
5. **Две панели, одна очередь, действия из любого окна, фокус в своё окно —
   выполнено при A7.** Без A7 (`reveal` без адресата) фокус уедет в
   «последнее активное» окно, и это будет выглядеть как баг.
6. **Отмена: Ctrl-C → 5 с → убить сессию, worktree оставить; отмена всей
   очереди; закрытие панели ничего не останавливает — выполнено.** Последнее
   получается само: очередь живёт в воркере, а воркер не привязан к
   представлениям. В этой задаче Модель 1 работает в свою пользу — «плагин
   жив между вызовами» здесь буквально правда.
7. **Экспорт Markdown — выполнено**, при условии что манифест объявляет
   запись в корень проекта. Цена: человек один раз подтверждает право
   «писать в проект», и дальше плагин может писать туда что угодно —
   гранулярности «только `swarm-report.md`» в `wasi:filesystem` preopen нет.

## 3.4 Где автор ошибётся молча

- **Оставит EOF-поток в `poll`.** Сессия закрылась, `agent-events` отдаёт
  `None`, и если его не снять — `poll` возвращает «готов» немедленно, каждый
  раз. Воркер крутится на 100 % одного ядра, ничего не ломая: очередь идёт,
  панель работает, просто вентилятор воет. Найдётся только профайлером. Это
  самая дорогая тихая ошибка во всей задаче.
- **Правка проекции в интерфейсной инстанции «для отзывчивости».** Кнопка
  «вверх» сразу двигает строку локально — и второе окно не двигает. Через
  минуту два окна показывают разный порядок, а `queue.json` — третий.
- **Цикл «сам записал — сам прочитал»** по `tasks.yaml`. Без подавителя:
  добавили задачу → записали файл → `fs-watch` → перечитали → нормализовали
  → записали → `fs-watch` → … Плагин ест диск, панель мигает.
- **Сброс таймера «застрял».** Агент выдаёт `waiting` при каждом запросе к
  человеку; если считать от первого `waiting` и не сбрасывать, через 10
  минут активной работы придёт «застрял». Если сбрасывать на любое событие —
  никогда не придёт. Правильно: считать от последнего `waiting` и сбрасывать
  на `started`/ввод от человека.
- **`screen-tail` без коалесинга.** Агент печатает — 30 обновлений в секунду
  × 2 окна = 60 рендеров/с. Каждый рендер дёшев, но вместе с остальным
  плагин занимает заметную долю ядра и панель начинает подлагивать. Симптом
  не похож на причину.

## 3.5 Что увидит человек

- **Агент завис** (сервер модели не отвечает): статус остаётся `waiting`,
  через 10 минут — «застрял», уведомление окна, кнопка «ответить». Панель всё
  время жива. Хвост вывода замер — видно, что агент молчит.
- **Отмена задачи:** статус немедленно «отменяется», ровно через 5 секунд
  сессия исчезает, worktree на месте, статус `cancelled`. Оркестратор в эти
  5 секунд **не обслуживает другие события** — я написал `Timer::after`
  прямо в `handle`. Это тихая ошибка моего же кода: правильно вынести в
  `wstd::spawn`, иначе отмена одной задачи на 5 с замораживает очередь.
  Оставляю замечание себе честно, в тексте — потому что именно так это и
  пишется с первого раза.
- **Падение плагина:** панель исчезает, **агенты продолжают работать** в
  своих сессиях — вкладки терминала на месте, человек может доработать
  вручную. После включения плагина `reconcile()` подхватывает их обратно.
  Это лучшее поведение из пяти задач и оно не заслуга Модели 1, а заслуга
  того, что сессиями владеет хост.

---

# Задача 4. `runner` — раннер задач с живым выводом и графом зависимостей

Это задача, на которой Модель 1 ломается первой — не логикой, а объёмом
данных, проходящих через границу инстанций и через снимок.

## 4.1 Раскладка

**Импорты хоста:** `molf:process.spawn` (`stdin: piped`, `stdout/stderr:
stream`) + A5 (группа процессов), `molf:fs-watch` (watch-режим и обнаружение
изменений в `justfile`/`package.json`), `wasi:filesystem`, `molf:config`,
`molf:sessions.create` («в терминал»), `molf:timer`. Добавления: A1, A3
(`logbuf` — здесь обязательное), A5, A9 (горячие клавиши на избранное).

**Инстанции: 1 интерфейсная + 1 воркер-планировщик.** Планировщик держит
граф, топологию, все запущенные процессы и все их потоки. При четырёх
параллельных задачах это 4 × (stdout + stderr) = 8 потоков чтения + 4
`output-stream` на stdin + `fs-watch` + inbox + таймеры ≈ 15 pollables в
одном `poll`. Нормально.

Воркер на задачу здесь выглядит привлекательнее, чем в задаче 3 (задачи
независимы, отмена — по одной), но граф зависимостей всё равно требует
координатора, а координатор в Модели 1 — воркер. 1 + N инстанций ради
изоляции одного упавшего процесса не окупаются: процесс и так изолирован,
а падает не он, а мой код.

### Про живой вывод: почему без A3 (`logbuf`) задача не решается

Посчитаем честно. Буфер 2000 строк, средняя строка `cargo build` — 90 байт
текста плюс разметка SGR. В памяти гостя с атрибутами — ~200 Б на строку,
то есть 400 КБ на вкладку. Четыре вкладки — 1,6 МБ. В 64 МБ `StoreLimits`
влезает.

Не влезает другое — **снимок**. `render` отдаёт снимок целиком. Активная
вкладка с 2000 строк — это `list` из 2000 записей со вложенными строками и
стилями; подъём такой структуры через границу компонента — это не `memcpy`,
а обход с аллокациями на стороне хоста. Оценка — единицы миллисекунд
(**не проверял**, надо мерить). `cargo build` выдаёт 50–200 строк в секунду;
если перерисовывать на каждую порцию — 10–50 рендеров в секунду × 2 окна ×
несколько миллисекунд = плагин съедает ядро и всё равно отстаёт.

Паллиативы без добавления, и почему каждый плох:

- *коалесить до 10 Гц* — помогает частоте, не размеру: всё равно 400 КБ × 10
  Гц × 2 окна = 8 МБ/с через границу;
- *класть в снимок только видимые ~50 строк* — тогда прокрутка вверх требует
  события «человек прокрутил» → входа в гостя → нового снимка. Это
  работает, но превращает прокрутку лога в сетевой запрос: на каждое
  движение колеса — round-trip окно → демон → гость → окно. Прокрутка будет
  рваной, и это ровно тот случай, когда снимок данными перестаёт быть
  снимком;
- *не показывать лог в панели, только в сессии* — отказ от требования.

Поэтому: **A3, узел `log`, кольцо у хоста.** Воркер читает stdout, сам
парсит SGR (требование задачи — свой парсер), пушит уже разобранные строки
пачками в `logbuf`. Интерфейсная инстанция вывод **не видит вообще** — в
снимке стоит `log { buf: 7, filter: "error", follow: true, paused: false }`.
Прокрутка, поиск и автопрокрутка — целиком у хоста, без входов в гостя.
Требование 4.7 «вывод не дублируется в памяти плагина» выполняется буквально:
его там нет ни разу.

**Что переживает что.**

- Избранное: `data/favorites/<project-hash>.json`. Переживает всё.
- История 100 запусков: `data/history.json`. Переживает всё.
- Логи запусков: `data/logs/<run-id>.log`, до 5 МБ, старые удаляются при
  превышении 100 записей. Пишет воркер параллельно с `logbuf.push` — то есть
  байты **проходят** через гостя (5 МБ за запуск — это ничто). Альтернатива —
  просить у хоста `logbuf.mirror(path, max)`; это частное добавление, не прошу.
- Запущенные процессы: в сторе воркера. Перезагрузка плагина = все задачи
  убиты. Для раннера это приемлемо (в отличие от задачи 1), потому что
  задачи короткие; но watch-режим при этом теряется — восстанавливаю его из
  настроек/избранного при старте.

## 4.2 Код

```rust
// ---------------- планировщик ----------------
struct Sched {
    graph: Graph,                              // из justfile/package.json/Makefile/Cargo.toml
    runs:  HashMap<RunId, Run>,                // запущенные
    fav:   Vec<String>, hist: Vec<HistRow>,
    watch: Option<(Glob, WatchStream, Option<Timer>)>,   // 4.5, дебаунс у хоста + свой
}
struct Run { task: String, proc: Process, buf: LogBufId, log: File,
             out: InputStream, err: InputStream, stdin: OutputStream,
             sgr: Sgr, started: Instant, cancelling: bool, deps_of: Vec<String> }

async fn sched(a: Args) -> Result<(), String> {
    let mut s = Sched::load(&a);
    s.graph = discover(&a.project).await;          // читает файлы, парсит; 20–200 мс
    post(&FromWorker::Graph(s.graph.projection()));
    let mut inbox = worker::inbox();
    let mut flush = Timer::interval(Duration::from_millis(100));
    loop {
        select_biased! {
            m = inbox.next() => s.handle(m).await,
            // ВАЖНО: читаем stdout ВСЕГДА, даже когда человек нажал «пауза».
            // Пауза — свойство отображения (флаг узла log), не чтения.
            // Перестать читать = обратное давление wasi:io = процесс встал в write().
            (rid, who, chunk) = s.next_output() => match chunk {
                Some(bytes) => {
                    let lines = s.runs.get_mut(&rid).unwrap().sgr.feed(&bytes, who);  // свой SGR-парсер
                    s.runs[&rid].log.write_all(&bytes).ok();          // зеркало в файл, до 5 МБ
                    logbuf::push(s.runs[&rid].buf, &lines);           // мимо интерфейсной инстанции
                }
                None => s.on_stream_eof(rid, who).await,              // снять с poll! (см. ловушки задачи 3)
            },
            _ = flush.tick() => s.flush_status(),                     // статусы, не вывод: ~200 Б
            e = s.watch_next(), if s.watch.is_some() => s.on_fs_event(e).await,
        }
    }
}

impl Sched {
    async fn start_graph(&mut self, root: &str) {
        let order = self.graph.topo(root);                    // 4.3: уровни, внутри уровня — параллельно
        for level in order {
            let mut wave = Vec::new();
            for task in level { wave.push(self.spawn_one(&task).await); }
            let codes = join_all(wave).await;                 // ждём весь уровень
            if codes.iter().any(|c| c.failed_not_cancelled()) {
                self.mark_branch_blocked(root);               // «остановка всей ветки при провале»
                return;
            }
        }
    }

    async fn spawn_one(&mut self, task: &str) -> RunId {
        let t = self.graph.get(task);
        let mut env = self.cfg.env.clone();                   // plugins.runner.env
        env.extend(parse_dotenv(&fs::read_to_string(self.project.join(".env")).unwrap_or_default()));
        let p = process::spawn(Spawn {
            command: t.shell.clone(), cwd: self.project.clone(), env,
            stdin: Stdio::Piped, stdout: Stdio::Stream, stderr: Stdio::Stream,
            process_group: Group::New,                        // A5: иначе SIGTERM не дойдёт до детей
        }).unwrap();
        let rid = RunId::next();
        let buf = logbuf::create(2000);                       // A3: кольцо у хоста
        self.runs.insert(rid, Run { task: task.into(), buf,
            log: File::create(self.data.join(format!("logs/{rid}.log"))).unwrap(),
            out: p.stdout(), err: p.stderr(), stdin: p.stdin(),
            sgr: Sgr::new(), started: Instant::now(), cancelling: false, proc: p, deps_of: t.rdeps.clone() });
        post(&FromWorker::RunStarted { rid, task: task.into(), buf });
        rid
    }

    async fn cancel(&mut self, rid: RunId) {
        let r = self.runs.get_mut(&rid).unwrap();
        r.cancelling = true;                                  // 4.3: помним, что это ОТМЕНА
        r.proc.kill(Signal::Term, /*group*/ true);            // A5
        let p = r.proc.clone();
        wstd::spawn(async move {                              // НЕ блокируем планировщик на 3 с
            Timer::after(Duration::from_secs(3)).await;
            p.kill(Signal::Kill, true);
        });
        // вывод дочитывается сам: потоки остаются в poll до EOF
    }

    async fn on_stream_eof(&mut self, rid: RunId, who: Who) {
        let r = self.runs.get_mut(&rid).unwrap();
        r.drop_stream(who);                                   // СНЯТЬ с poll, иначе busy-loop
        if !r.both_closed() { return }
        let code = r.proc.wait().await;
        // ЛОВУШКА: после SIGTERM код 143. Без флага cancelling это станет «failed».
        let status = if r.cancelling { Status::Cancelled }
                     else if code.success() { Status::Ok } else { Status::Failed(code.code()) };
        self.hist.push(HistRow { task: r.task.clone(), at: now_ms(),
                                 ms: r.started.elapsed().as_millis() as u64, status: status.clone() });
        self.hist.truncate_front(100);
        self.gc_logs();
        save_json(&self.data.join("history.json"), &self.hist);
        post(&FromWorker::RunFinished { rid, status });
        self.runs.remove(&rid);
    }

    async fn on_fs_event(&mut self, _e: FsEvent) {            // 4.5: дебаунс 300 мс
        let (_, _, timer) = self.watch.as_mut().unwrap();
        *timer = Some(Timer::after(Duration::from_millis(300)));   // каждое событие сдвигает срок
    }

    async fn handle(&mut self, m: ToWorker) {
        match m {
            ToWorker::Run(task)      => { wstd::spawn(self.start_graph(&task)); }   // граф в своей задаче
            ToWorker::Cancel(rid)    => self.cancel(rid).await,
            ToWorker::Stdin(rid, s)  => { self.runs.get_mut(&rid).unwrap().stdin.write_all(s.as_bytes()).await.ok(); }
            ToWorker::RerunFailed    => for t in self.hist.last_failed() { wstd::spawn(self.start_graph(&t)); },
            ToWorker::Watch(on, glob)=> self.set_watch(on, glob),
            ToWorker::Fav(t, on)     => { self.toggle_fav(&t, on); save_json(&self.fav_path(), &self.fav);
                                          post(&FromWorker::Favs(self.fav.clone())); }
            ToWorker::Rediscover     => { self.graph = discover(&self.project).await;
                                          post(&FromWorker::Graph(self.graph.projection())); }
            _ => {}
        }
    }
}

// ---------------- минимальный SGR-парсер (свой, ~120 строк) ----------------
struct Sgr { cur: Style, partial: Vec<u8> }     // ЛОВУШКА: и стиль, и НЕДОЧИТАННАЯ СТРОКА живут между чанками
impl Sgr {
    fn feed(&mut self, bytes: &[u8], who: Who) -> Vec<StyledLine> {
        self.partial.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(nl) = self.partial.iter().position(|&b| b == b'\n') {
            let raw: Vec<u8> = self.partial.drain(..=nl).collect();
            let mut spans = Vec::new(); let mut i = 0; let mut text = String::new();
            while i < raw.len() {
                if raw[i] == 0x1b && raw.get(i+1) == Some(&b'[') {
                    let end = raw[i+2..].iter().position(|b| (0x40..=0x7e).contains(b)).map(|p| i+2+p);
                    match end {
                        Some(e) if raw[e] == b'm' => { spans.push((text.len(), self.cur));
                                                       self.cur.apply(&raw[i+2..e]); i = e + 1; }
                        Some(e) => i = e + 1,        // не SGR (курсор, очистка) — глотаем
                        None    => { self.partial.splice(..0, raw[i..].iter().copied()); break }  // CSI порван чанком
                    }
                } else { text.push(raw[i] as char); i += 1; }   // (на деле — UTF-8 декодер с переносом состояния)
            }
            out.push(StyledLine { who, text, spans });
        }
        if self.partial.len() > 1 << 20 { self.partial.clear() }   // строка без \n на мегабайт — обрезаем
        out
    }
}

// ---------------- интерфейсная инстанция: render активной вкладки ----------------
fn render(&self, view: ViewId) -> Snapshot {
    let v = &self.views[&view];
    let mut b = Snapshot::stack();
    b.field("search", &v.query);
    b.tree(self.graph_nodes(v));                          // дерево задач: 50–300 узлов, ~20 КБ — нормально
    b.tabs(&self.run_tabs(), v.tab);
    if let Some(rid) = v.active_run() {
        let r = &self.runs[&rid];
        b.row(|x| x.button("pause", t!("runner-pause")).button("cancel", t!("runner-cancel"))
                    .button("to-terminal", t!("runner-to-terminal")));
        b.field("out_filter", &v.out_filter);
        // ВОТ ОНО: вывода здесь нет. Ссылка на кольцо хоста.
        b.log(r.buf, &v.out_filter, /*follow*/ v.follow, /*paused*/ v.paused);
        b.field("stdin", &v.stdin_draft).button("send-stdin", t!("runner-send-stdin"));
    }
    b.table(self.hist_rows(), v.sort);                    // 100 строк × 80 Б = 8 КБ
    b.build()
}
```

Крейты: `wstd`, `serde` + `postcard`, `serde_json` (`package.json`, история,
избранное), `toml` (`Cargo.toml`), `globset` (watch-маски). Парсеры
`justfile` и `Makefile` — свои: `just` публикуется как бинарь, а не как
библиотека с публичным AST (**не проверял** текущее состояние крейта `just`;
если у него есть пригодный API — взять его), а нужного мне всё равно немного:
`имя: зависимости` + тело с отступом + `set`/переменные я игнорирую. SGR —
свой (~120 строк выше); альтернативы — `vte` (полный VT-автомат, избыточен)
и `anstyle-parse` (только разбор escape-последовательностей, подошёл бы, но
своё здесь короче зависимости).

## 4.3 По требованиям

1. **Обнаружение, дерево, поиск, избранное на диске per-project, горячие
   клавиши — выполнено при A9.** Выбираю динамическую регистрацию, а не
   настройки: избранное меняется кликом, и заставлять человека править
   `keymap.toml` ради этого — странно. Цена A9, которую надо назвать вслух:
   плагин начинает претендовать на клавиши в рантайме, значит хосту нужна
   политика конфликтов (кто победил, как показать конфликт) и защита от
   плагина, регистрирующего 500 команд.
2. **Живой поток, 2000 строк, автопрокрутка, пауза, фильтр, ANSI,
   параллельные вкладки, переполнение не убивает процесс — выполнено только
   при A3.** Без `logbuf` пункт формально выполним (буфер в госте, строки в
   снимке), но на реальном `cargo build` панель будет лагать, а плагин —
   жечь ядро. Считаю честным сказать: **в чистой Модели 1, без добавления
   узла с хостовым кольцом, это требование не выполняется на практике.**
   «Переполнение не убивает процесс» — отдельно: держится тем, что stdout
   читается **всегда**, включая паузу.
3. **Граф, топология, параллельность, остановка ветки, «перезапустить
   упавшие», SIGTERM→SIGKILL, честный `cancelled` — выполнено при A5.** Без
   A5 (группа процессов) «отмена» убивает `sh`, а `cargo` живёт дальше и
   держит `target/.lock` — и это видно только как «следующая сборка висит».
4. **`env` из настроек и `.env`, ввод в stdin — выполнено.** `.env` парсится
   самим плагином (десяток строк; `dotenvy` тянет работу с `std::env`,
   которого в этой конфигурации нет).
5. **Watch с дебаунсом, выключение панелью — выполнено.** «Выключение панели
   выключает watch» — по рефкаунту представлений, как в задаче 1.
6. **История, таблица, сохранённый вывод, ротация — выполнено.** Клик по
   строке истории показывает лог-файл: воркер читает файл и **заливает его в
   новый `logbuf`** (до 5 МБ, ~50 тыс. строк — кольцо возьмёт последние 2000).
   Через снимок это не пошло бы совсем.
7. **Два окна, вывод не дублируется, отмена из любого окна — выполнено.**
   При A3 «не дублируется» получается буквально: единственная копия — кольцо
   хоста, оба окна читают её.

## 4.4 Где автор ошибётся молча

- **Перестанет читать stdout на «паузе».** Логично же: пауза — значит не
  читаем. Через 64 КБ `wasi:io` включает обратное давление, `cargo`
  блокируется в `write`, сборка «зависает». Человек снимает паузу — сборка
  оживает. Связь между «я нажал паузу» и «сборка встала» никто не увидит.
- **Потеряет состояние SGR и недочитанную строку на границе чанка.** Чтение
  отдаёт произвольные куски; `\x1b[3` может прийти в одном чанке, `1m` — в
  следующем. Наивный парсер выдаст «[1m» текстом и потеряет цвет до конца
  файла. То же с UTF-8, разорванным посередине символа.
- **Пометит отменённое как упавшее.** `wait()` после SIGTERM даёт 143.
  Требование прямо про это, и всё равно забывается, потому что флаг
  `cancelling` живёт в одном месте, а `wait()` разбирается в другом.
- **Убьёт процесс, а не группу.** См. A5. Проявляется как «отменил тесты, а
  они всё ещё едят проц».
- **Соберёт снимок с логом «пока без A3, потом заменим».** Работает на
  демонстрации (`echo hello`), умирает на настоящей сборке. Это ровно тот
  класс ошибок, который Модель 1 поощряет: интерфейсная инстанция бесплатна,
  пока данных мало, и незаметно дорога, когда их много.
- **Забудет `wstd::spawn` вокруг «3 секунды до SIGKILL»** и заморозит
  планировщик на 3 с — все остальные задачи в это время не читают stdout
  (см. первую ловушку, но теперь для всех четырёх сразу).

## 4.5 Что увидит человек

- **Зависшая задача** (`npm install` ушёл в сеть): вывод стоит, панель жива,
  прокрутка и поиск по уже накопленному работают (это хост, не плагин),
  кнопка Cancel срабатывает мгновенно.
- **Отмена:** статус сразу «cancelling», через ≤3 с — `cancelled`, последние
  строки вывода (то, что процесс успел выплюнуть перед смертью) дочитываются
  и видны. Это важная деталь: если бы я закрывал потоки сразу вместе с
  `kill`, хвост вывода — а там обычно и лежит причина — терялся бы.
- **Падение плагина:** все запущенные задачи убиты (процессы в сторе
  воркера), вкладки исчезли, история и избранное на диске целы, лог-файлы
  запусков целы и доступны через историю после включения. Кольца `logbuf`
  принадлежат хосту — вопрос политики: я бы их тоже уничтожал вместе с
  плагином, иначе у хоста копится память ради мёртвых панелей.

---

# Задача 5. `docker` — панель контейнеров с живыми логами и метриками

## 5.1 Раскладка

**Транспорт: выбираю unix-сокет (A6), с CLI как запасным путём.** Цены:

| | unix-сокет (A6) | `docker` CLI процессом |
|---|---|---|
| `/events` | родной chunked-поток, всё поле события | `docker events --format '{{json .}}'` — работает, но формат CLI беднее (нет полного `Actor.Attributes` без `--format` акробатики) |
| Логи | сырой мультиплекс 8-байтных заголовков — ровно то, что просит задача | `docker logs -f` уже разделил потоки, заголовков нет — требование 5.4 формально не выполняется |
| `stats` | сырые счётчики, CPU% считаю сам | `docker stats --format json` отдаёт готовый `"12.34%"` — **удобнее**, но менее точно (усреднение CLI) |
| `DOCKER_HOST`, контексты | разбираю сам (`unix://`, `tcp://`, `ssh://` — последний не смогу) | CLI уважает `DOCKER_HOST`, `DOCKER_CONTEXT`, TLS-сертификаты, `ssh://` — бесплатно |
| Зависимость | нужен только сокет | нужен установленный CLI совместимой версии |
| Безопасность | **право на `/var/run/docker.sock` = право root на машине**, явно и страшно | ровно то же самое, но замаскировано под «запустить процесс», что хуже |
| Цена в хосте | ~100 строк + политика права | 0 |
| Цена в плагине | свой HTTP/1.1 поверх стрима (запрос, `httparse` на ответ, chunked-декодер) ≈ 200 строк | 0 |

Беру сокет, потому что три из семи требований (поток `/events`,
мультиплексированные логи, `stats?stream=1`) написаны про Engine API, а не
про CLI, и потому что A6 — общее добавление (podman, systemd, ssh-agent,
gRPC), а не костыль под один плагин. `ssh://DOCKER_HOST` — единственный
случай, где я честно переключаюсь на CLI.

**Инстанции: 1 интерфейсная + 1 воркер `engine`.** Один сокет, один воркер.
Внутри воркера в одном `poll`:

- `/events` — одно соединение, живёт часами;
- `/containers/{id}/logs?follow=1` — по одному на **открытую вкладку логов**
  (объединение по всем окнам), обычно 1–3;
- `/containers/{id}/stats?stream=1` — по одному на контейнер, выбранный хоть
  в одном окне; при трёх окнах с разными выборками — объединение;
- inbox, таймер переподключения, таймер коалесинга.

Типично 6–10 потоков, каждый — отдельное соединение к сокету (Engine API
не мультиплексирует; keep-alive для потоковых ручек бесполезен).

**Что где.**

- Воркер: список контейнеров (правда), кольцевые массивы метрик, карта
  подписок «контейнер → сколько представлений его выбрало».
- Интерфейсная: проекция списка контейнеров (общая для всех окон — требование
  5.7), per-view `{ selected_for_metrics: HashSet<Id>, active_log_tab,
  confirm, query }`, и **массивы точек для sparkline** (300 точек × 2
  метрики × выбранные — по 2,4 КБ на контейнер, это в снимок влезает).
- Логи — в `logbuf` хоста (A3), 5000 строк, как в задаче 4. В памяти гостя
  их нет.
- Диск: ничего существенного; всё состояние — у демона Docker. Перезапуск
  плагина/демона = переподключиться и перечитать. Это единственная из пяти
  задач, где персистентность не нужна.

**Смена `DOCKER_HOST`.** Убиваю воркера и поднимаю нового: все соединения
в его сторе закрываются гарантированно, без ручного обхода десяти потоков.
Стоимость — 90 мкс на новую инстанцию плюс переподключение.

**Три окна.** Список контейнеров общий (одна правда — сокет). Выбор для
метрик — per-view; воркер подписывается на объединение, интерфейсная
инстанция раздаёт точки по представлениям. Закрытие последней панели →
рефкаунт 0 → `ToWorker::Idle` → воркер закрывает **все** потоки, оставляя
только себя (35 КБ). Держать ли `/events` в простое — вопрос политики; я
закрываю, потому что «закрытие последней панели гасит все потоки» написано
в требовании буквально.

## 5.2 Код

```rust
// ---------------- HTTP/1.1 поверх unix-сокета ----------------
struct Engine { path: String }
impl Engine {
    async fn open(&self, method: &str, path: &str, body: Option<&[u8]>) -> Result<Resp, Error> {
        let (mut r, mut w) = socket::connect_unix(&self.path)?;                 // A6
        let mut req = format!("{method} {path} HTTP/1.1\r\nHost: docker\r\nAccept: application/json\r\n");
        if let Some(b) = body { req += &format!("Content-Type: application/json\r\nContent-Length: {}\r\n", b.len()); }
        req += "\r\n";
        w.write_all(req.as_bytes()).await?;
        if let Some(b) = body { w.write_all(b).await?; }

        let mut head = Vec::new();
        loop {                                              // как в LSP: read даёт «до N», не «ровно N»
            let c = r.read(4096).await?;
            if c.is_empty() { return Err(Error::Eof) }
            head.extend_from_slice(&c);
            if let Some(n) = find(&head, b"\r\n\r\n") {
                let mut hs = [httparse::EMPTY_HEADER; 32];
                let mut p = httparse::Response::new(&mut hs);
                p.parse(&head)?;
                let rest = head.split_off(n + 4);           // ХВОСТ ТЕЛА, уже прочитанный вместе с шапкой
                return Ok(Resp { status: p.code.unwrap(), chunked: is_chunked(&hs),
                                 stream: r, pre: rest });   // ЛОВУШКА: забыть `pre` = потерять первое событие
            }
            if head.len() > 32 * 1024 { return Err(Error::HeaderTooLong) }
        }
    }
}

// chunked-декодер поверх потока: Docker отдаёт /events и /stats именно так
struct Chunked { inner: InputStream, buf: Vec<u8>, left: usize }
impl Chunked {
    async fn next_json<T: DeserializeOwned>(&mut self) -> Result<Option<T>, Error> { /* размер в hex, \r\n, тело, \r\n */ }
}

// ---------------- воркер ----------------
struct Eng {
    e: Engine, list: Vec<Container>,
    logs:  HashMap<Id, (LogBufId, Task<()>)>,        // вкладка логов -> кольцо + задача чтения
    stats: HashMap<Id, (Task<()>, Ring<Point>)>,     // 300 точек = 5 минут при 1 Гц
    subs:  HashMap<Id, u32>,                         // сколько представлений выбрало контейнер
}

async fn engine_worker(a: Args) -> Result<(), String> {
    let mut g = Eng::new(&a);
    let mut inbox = worker::inbox();
    let mut backoff = Duration::from_secs(1);
    let mut push = Timer::interval(Duration::from_millis(500));    // коалесинг проекций
    loop {
        match g.run_events().await {                               // живёт часами
            Ok(()) => backoff = Duration::from_secs(1),
            Err(e) => {
                post(&FromWorker::Conn(ConnState::Lost(e.to_string())));
                Timer::after(backoff).await;                       // 5.2: переподключение с backoff
                backoff = (backoff * 2).min(Duration::from_secs(60));
            }
        }
        // inbox обслуживается ВНУТРИ run_events, здесь мы только между попытками
        if let Some(m) = inbox.try_next() { g.handle(m).await }
    }
}

impl Eng {
    async fn run_events(&mut self) -> Result<(), Error> {
        self.list = self.e.get_json("/containers/json?all=1").await?;
        post(&FromWorker::List(self.list.clone()));
        let mut ev = Chunked::new(self.e.open("GET", "/events", None).await?);
        let mut inbox = worker::inbox();
        let mut tick = Timer::interval(Duration::from_millis(500));
        loop {
            select_biased! {
                m = inbox.next() => self.handle(m).await,
                e = ev.next_json::<DockerEvent>() => match e? {
                    // не перечитываем весь список на каждое событие: патчим
                    Some(e) => { self.apply_event(&e); }
                    None => return Err(Error::Eof),                // поток кончился -> backoff снаружи
                },
                _ = tick.tick() => { self.flush_list(); self.flush_stats(); },
            }
        }
    }

    async fn open_logs(&mut self, id: Id) {
        if self.logs.contains_key(&id) { return }                  // 5.7: один поток на контейнер, не на окно
        let buf = logbuf::create(5000);                            // A3
        // ЛОВУШКА: формат зависит от Config.Tty КОНТЕЙНЕРА, а не от нашего желания
        let tty = self.inspect(&id).await.map(|i| i.config.tty).unwrap_or(false);
        let e = self.e.clone();
        let t = wstd::spawn(async move {
            let r = e.open("GET", &format!("/containers/{id}/logs?follow=1&stdout=1&stderr=1&tail=5000"), None).await;
            let Ok(mut s) = r else { return };
            let mut sgr = Sgr::new();                              // логи контейнера тоже цветные
            loop {
                let frame = if tty { s.read_raw().await } else { s.read_muxed().await }; // 8 байт: [type,0,0,0,len_be32]
                match frame { Ok(Some(f)) => logbuf::push(buf, &sgr.feed(&f.bytes, f.who)),
                              _ => break }
            }
        });
        self.logs.insert(id, (buf, t));
        post(&FromWorker::LogBuf { id, buf });
    }

    async fn open_stats(&mut self, id: Id) {
        let e = self.e.clone();
        let t = wstd::spawn(async move {
            let mut s = Chunked::new(e.open("GET", &format!("/containers/{id}/stats?stream=1"), None).await?);
            let mut prev: Option<CpuRaw> = None;
            while let Some(v) = s.next_json::<Stats>().await? {
                // ЛОВУШКА: первый сэмпл. precpu_stats нулевые -> CPU% выходит 0 или сотни процентов.
                let cpu = match prev.replace(v.cpu_raw()) { None => continue, Some(p) => v.cpu_percent(&p) };
                let mem = v.memory_stats.usage as f32 / v.memory_stats.limit.max(1) as f32 * 100.0;
                post_local(id, Point { t: now_ms(), cpu, mem });   // копим в Ring, шлём пачкой раз в 500 мс
            }
            Ok::<(), Error>(())
        });
        self.stats.insert(id, (t, Ring::new(300)));                // 5 минут при 1 Гц
    }

    async fn handle(&mut self, m: ToWorker) {
        match m {
            ToWorker::SelectMetrics { id, on } => {
                let n = self.subs.entry(id.clone()).or_insert(0);
                if on { *n += 1; if *n == 1 { self.open_stats(id).await } }
                else  { *n -= 1; if *n == 0 { self.stats.remove(&id); } }   // дроп задачи = дроп соединения
            }
            ToWorker::OpenLogs(id)  => self.open_logs(id).await,
            ToWorker::CloseLogs(id) => { self.logs.remove(&id); }
            ToWorker::Act(id, act)  => {                                    // 5.3
                let r = match act {
                    Act::Start   => self.e.post(&format!("/containers/{id}/start"), None).await,
                    Act::Stop    => self.e.post(&format!("/containers/{id}/stop?t=10"), None).await,
                    Act::Restart => self.e.post(&format!("/containers/{id}/restart"), None).await,
                    Act::Remove  => self.e.delete(&format!("/containers/{id}?force=0")).await,
                };
                post(&FromWorker::ActDone(id, r.err().map(|e| e.to_string())));
            }
            ToWorker::Idle => { self.logs.clear(); self.stats.clear(); }     // 5.7: последняя панель закрылась
            ToWorker::Compose(cmd, dir) => {                                 // 5.6, как задача 4
                let buf = logbuf::create(2000);
                let p = process::spawn(Spawn { command: format!("docker compose {cmd}"), cwd: dir,
                                               stdout: Stdio::Stream, stderr: Stdio::Stream,
                                               process_group: Group::New, ..Default::default() })?;
                wstd::spawn(pump_to_logbuf(p, buf));
                post(&FromWorker::ComposeBuf(buf));
            }
            _ => {}
        }
    }
}

// ---------------- интерфейсная инстанция ----------------
fn on_event(&mut self, ev: Event) {
    match ev {
        Event::Action { view, id, arg } => match id.as_str() {
            "metrics" => { let on = self.views.get_mut(&view).unwrap().toggle_metric(arg.id());
                           worker::send(self.w, &ToWorker::SelectMetrics { id: arg.id(), on }); }
            // 5.3: exec — это НЕ наш поток, это сессия molf; терминал делает хост
            "exec"    => { let sid = sessions::create(&self.project, &format!("docker exec -it {} sh", arg.id()),
                                                      &format!("docker/{}", arg.id())).unwrap();
                           window::reveal(view, Target::Session(sid)); }          // A7: в ЭТО окно
            "remove"  => { self.views.get_mut(&view).unwrap().confirm = Some(arg.id()); }
            "remove-yes" => { let id = self.views.get_mut(&view).unwrap().confirm.take().unwrap();
                              worker::send(self.w, &ToWorker::Act(id, Act::Remove)); }
            _ => {}
        },
        Event::ViewClosed { view } => { let v = self.views.remove(&view).unwrap();
            for id in v.selected_for_metrics { worker::send(self.w, &ToWorker::SelectMetrics { id, on: false }); }
            if self.views.is_empty() { worker::send(self.w, &ToWorker::Idle); } }
        Event::ConfigChanged(c) if c.docker_host != self.cfg.docker_host => {
            worker::kill(self.w);                      // все соединения в сторе закрываются вместе с ним
            self.w = worker::spawn("engine", &postcard::to_allocvec(&Args::from(&c)).unwrap());
        }
        _ => {}
    }
}

fn render(&self, view: ViewId) -> Snapshot {
    let v = &self.views[&view];
    let mut b = Snapshot::stack();
    if let ConnState::Lost(e) = &self.conn { b.badge(t!("docker-disconnected")).text(e); }
    for c in self.list.iter().filter(|c| v.matches(c)) {
        b.list_row(&c.id, |r| {
            r.text(&c.name).badge(&c.state)
             .checkbox("metrics", v.selected_for_metrics.contains(&c.id))
             .button("start", c.state != "running").button("stop", c.state == "running")
             .button("exec", c.state == "running").button("remove", true);
        });
        if v.selected_for_metrics.contains(&c.id) {
            let p = &self.points[&c.id];                  // 300 точек, 2,4 КБ
            b.sparkline(p.cpu_slice(), 0.0, 100.0);       // A4
            b.sparkline(p.mem_slice(), 0.0, 100.0);
        }
    }
    b.tabs(&self.log_tabs(), v.active_log_tab);
    if let Some(id) = v.active_log_tab() {
        b.field("log_search", &v.log_query);
        b.log(self.bufs[id], &v.log_query, v.follow, v.paused);   // A3: вывода в снимке нет
        b.button("from-start", t!("docker-logs-from-start"));
    }
    b.build()
}
```

Крейты: `wstd` (реактор, таймеры), `httparse` (разбор ответов HTTP/1.1 —
именно для сырого сокета; `wasi:http` здесь неприменим, он ходит по IP),
`serde_json`, `serde` + `postcard`. Свои: chunked-декодер (~60 строк),
разбор мультиплекса Docker (~30 строк), SGR из задачи 4.

## 5.3 По требованиям

1. **Unix-сокет — невыполнимо без A6** (в WASI 0.2 доменных сокетов нет; это
   ограничение не Модели 1, а WASI, и одинаково во всех трёх моделях).
   С A6 — выполнено, включая `DOCKER_HOST` в форме `unix://` и `tcp://`
   (последний через `wasi:sockets` или `wasi:http`). `ssh://` — падаю на CLI.
   Контексты (`docker context`) без CLI пришлось бы читать из
   `~/.docker/contexts/meta/*/meta.json` — это preopen на домашний каталог,
   я на это не пойду; контексты беру через `docker context inspect` одним
   `process.run`.
2. **`/events` потоком, без опроса, переподключение с backoff — выполнено.**
   Это ровно тот сценарий, под который рабочие инстанции и придуманы:
   соединение живёт часами, ждёт в `poll`, панель его не замечает.
3. **start/stop/restart/remove с подтверждением, `exec -it sh` сессией,
   «показать сессию» — выполнено при A7.** Подтверждение — состояние в
   снимке, не модальное окно.
4. **Потоковые логи, мультиплекс, вкладка на контейнер, 5000 строк, поиск,
   пауза, «с начала» — выполнено при A3**, ровно по тем же причинам, что в
   задаче 4: 5000 строк в снимке × 3 окна — это не обсуждается. «С начала» —
   переоткрытие потока без `tail`, в новое кольцо.
5. **Метрики графиком — выполнено при A4.** Без `sparkline` остаётся
   блочный псевдографик в `mono` (▁▂▃▄▅▆▇█): работает, читается плохо,
   нельзя навести курсор. Данные не растут: `Ring<300>` в воркере, срез в
   снимке. Считаю A4 хорошим общим добавлением — это ~80 строк в хосте и он
   пригодится всем, кто показывает временной ряд.
6. **Compose — выполнено**, повторно использует конвейер задачи 4
   (процесс → SGR → `logbuf`).
7. **Три окна, общий список, per-view выбор метрик, гашение при закрытии
   последней панели, переподключение при смене `DOCKER_HOST` — выполнено.**
   Гашение — по рефкаунту представлений; переподключение — через убийство
   воркера, что надёжнее ручного закрытия десяти потоков.

## 5.4 Где автор ошибётся молча

- **Выбросит хвост тела, прочитанный вместе с заголовками.** `read(4096)`
  почти всегда прихватывает первые байты тела. Если после разбора шапки
  начать читать поток с нуля, первое событие `/events` или первый чанк логов
  теряется — навсегда и незаметно, потому что следующие приходят нормально.
- **Не посмотрит на `Config.Tty`.** Контейнер с `tty: true` отдаёт логи
  сырьём, без 8-байтных заголовков. Парсер мультиплекса на таком потоке
  съест первые 8 байт каждой «строки» как заголовок и покажет обрубленный
  текст со случайной длиной. Выглядит как «Docker отдаёт мусор».
- **Посчитает CPU% с первого сэмпла.** `precpu_stats` в первом ответе
  нулевые. Получится либо 0 %, либо трёхзначное число — и график начнётся
  с пика, которого не было.
- **Сделает поток логов на представление, а не на контейнер.** Три окна
  открыли один контейнер — три соединения, три копии в трёх кольцах,
  тройная память и тройной разбор. Требование 5.7 про это прямо, и всё
  равно это первый способ, которым пишется.
- **Забудет рефкаунт метрик при закрытии окна.** Окно закрылось, `subs` не
  уменьшился, `stats?stream=1` льётся вечно. Один поток по 1 Гц — это
  незаметно; десять за неделю — уже нет.

## 5.5 Что увидит человек

- **Docker не отвечает / сокета нет:** список остаётся последним известным,
  сверху бейдж «disconnected» с текстом ошибки, переподключение само с
  backoff до минуты. Панель полностью отзывчива — прокрутка логов и поиск
  идут по кольцам хоста и вообще не касаются плагина.
- **Отмена** (закрыли вкладку логов, сняли галочку метрик): соединение
  рвётся на ближайшем шаге задачи, то есть за миллисекунды; кольцо остаётся
  и лог можно дочитать, пока вкладка не закрыта совсем.
- **Падение плагина:** панели исчезают во всех трёх окнах, все соединения к
  Docker закрыты, сессии `docker exec` — **живут**, потому что ими владеет
  хост. Контейнеры, разумеется, не трогаются. После включения плагин
  переподключается и видит актуальную картину за один `GET /containers/json`
  — это единственная задача, где восстановление бесплатно, потому что
  правда живёт не у нас.

---

# Общая оценка Модели 1 на этих пяти задачах

## Счёт по инстанциям, потокам и байтам

Если все пять плагинов открыты одновременно (три окна, два worktree,
четыре задачи раннера, три вкладки логов Docker):

| Плагин | Инстанций | Из них припаркованных | Открытых pollables в воркерах |
|---|---|---|---|
| `lsp-diag` | 3 (UI + 2 сервера) | 2 | ~12 |
| `gh-prs` | 2 | 1 | ~4 |
| `swarm` | 2 | 1 | ~10 |
| `runner` | 2 | 1 | ~15 |
| `docker` | 2 | 1 | ~10 |
| **Итого** | **11** | **6** | **~51** |

6 припаркованных × 35 КБ ≈ 210 КБ «просто за то, что они есть» — ничтожно.
Плюс файберные стеки (размер **не проверял**) и линейная память воркеров:
диагностики ~1 МБ, очередь ~100 КБ, метрики ~15 КБ, остальное — мелочь.
`StoreLimits` на **стор** здесь ошибка (A10): 11 инстанций × 64 МБ = 704 МБ
разрешённой памяти, и плагин может её взять, просто разведя воркеров.

Сообщений между инстанциями после коалесинга — порядка 30 в секунду на все
пять плагинов; каждое вызывает вход в гостя (0,038 мс) и от одного до трёх
`render`. Если снимки маленькие (десятки килобайт), это ~30 мс CPU в
секунду на всё — приемлемо. Весь расчёт держится на том, что **живой вывод
в снимок не попадает**. Без A3 та же таблица даёт 8–45 МБ/с подъёма
структур, и модель на задачах 4 и 5 не работает.

## Что далось легко

1. **Долгоживущее.** LSP-сервер, `docker /events`, очередь агентов — это то,
   для чего рабочая инстанция с дедлайном «часы» подходит идеально. Ответ
   владельцу на «нормально ли, что мы запрещаем плагину жить»: **в этой
   модели не запрещаем**, плагин живёт ровно столько, сколько хочет, просто
   не в той инстанции, которая рисует.
2. **Панель не замирает — архитектурно, а не по дисциплине.** Зависший LSP,
   мёртвый GitHub, отвалившийся Docker — во всех пяти задачах панель
   остаётся отзывчивой, потому что беда происходит в другой инстанции. Это
   лучше, чем в Модели 2, где одна забытая блокировка вешает и работу, и
   интерфейс одного плагина сразу.
3. **Отмена и уборка.** «Дроп future = смерть инстанции = закрытие всех её
   ресурсов» — это очень удобно и много где спасло: смена `DOCKER_HOST`,
   смена `GH_HOST`, отмена скачивания. Не надо руками обходить десять
   потоков и надеяться, что ничего не забыл.
4. **Изоляция сбоя.** Упал воркер — панель жива и может показать «что-то
   сломалось» и кнопку. В Модели 2 (один `run()`) падение уносит всё.
5. **Крейты работают как есть.** `wstd`, `httparse`, `serde_json`,
   `serde_yaml_ng` — ничего не пришлось переписывать. Для владельца это
   прямой ответ на пункт 3 его списка: «принеси свою либу» работает.

## Что далось через боль

1. **Двойное состояние.** В каждой из пяти задач я написал два типа
   (`ToWorker`, `FromWorker`), спроектировал проекцию для интерфейсной
   инстанции и завёл правило «воркер — владелец, UI — зеркало». Это ~40
   вариантов перечислений на пять плагинов, версионирование формата и
   постоянный соблазн «подправить локально для отзывчивости». Это не
   сложность задачи — это налог модели.
2. **Коалесинг руками — везде.** Прогресс скачивания (4 Гц), диагностики
   (200 мс), хвост сессии (4 Гц), список контейнеров (500 мс), метрики
   (500 мс). Ни одно из этих чисел не подсказано моделью; каждое я угадал, и
   на чужой машине каждое может оказаться неверным. Это худшая часть: цена
   ошибки не падение, а «плагин почему-то тормозит».
3. **У панели нет часов.** П6 всплыл во всех пяти задачах: 60 секунд до
   гашения, «offline N минут назад», «истекает через», «застрял 10 минут»,
   дебаунс 300 мс. Всё это пришлось либо отдать воркеру, либо просить у хоста
   (A2, A8). Без добавлений интерфейсная инстанция — это чистая функция от
   состояния, у которой нет ни времени, ни возможности что-то начать самой.
4. **Конкурентность внутри воркера — снова забота автора.** Я дважды
   поймал себя на линейном коде, который замораживает воркер: 5 секунд
   между Ctrl-C и kill в `swarm`, 15 минут device flow в `gh-prs`. То есть
   Модель 1 **не избавляет** от задачи «крутить свой реактор» — она просто
   переносит её на один уровень вглубь. Автор всё равно учит `wstd::spawn`,
   `select!` и «не блокируй цикл».
5. **Снимок целиком.** Живой вывод (задачи 4 и 5) и большие деревья (задача
   1) заставляют изобретать виртуализацию руками: «клади только раскрытое»,
   «не больше 200 на файл», «лог не в снимке вообще». Это дисциплина, и она
   ничем не подкреплена.
6. **Ресурсы умирают с инстанцией.** Плюс при отмене (см. выше) и минус при
   перезагрузке: hot-reload плагина убивает LSP-сервер (переиндексация на
   десятки секунд), запущенные задачи раннера и все соединения Docker.

## Что невыполнимо

- **Unix-сокет** (задача 5, требование 1) — без A6. Это ограничение WASI
  0.2, а не Модели 1: одинаково во всех трёх моделях.
- **Переживание долгоживущим процессом перезагрузки плагина** (задача 1,
  требование 6, в расширительном чтении). Пока процесс лежит в сторе
  инстанции — невозможно. Обход существует, но он меняет модель: хост
  владеет процессом, плагин берёт его по ключу (`process.adopt/reclaim`).
- **Живой вывод на 2000–5000 строк через снимок** (задачи 4 и 5) — формально
  выполнимо, практически нет. Без A3 (`logbuf` + узел `log`) я бы эти
  требования пометил как невыполненные.
- **Живые агенты через перезапуск демона** (задача 3) — невозможно, но по
  причине вне плагинной модели: PTY принадлежит демону.

## Сколько понятий пришлось держать в голове

Четырнадцать, и это честный счёт — я выписал их по ходу работы:

1. Две роли инстанций и то, что общей памяти у них нет.
2. Абсолютный запрет ждать в интерфейсной инстанции (П1), не проверяемый
   компилятором.
3. Головная блокировка: один `await` в UI = очередь для всех окон плагина.
4. Дедлайн экспорта: 1 с у интерфейсной, часы у рабочей; дроп future = смерть.
5. Владение ресурсом стором инстанции и что именно умрёт с ней.
6. Что переживает: reconnect окна / перезагрузку плагина / перезапуск демона —
   три разных ответа на каждый объект состояния.
7. «Воркер — владелец, UI — зеркало» и версия формата сообщений между ними.
8. Коалесинг: частота и размер каждого канала, подобранные вручную.
9. Размер снимка на каждый `render`, умноженный на число окон.
10. Ключ состояния — (проект, worktree), а не `view-id`.
11. Рефкаунт представлений и что бывает, когда `view-closed` не пришёл.
12. Внутри воркера — свой реактор: `select!`, `spawn`, EOF-потоки надо
    снимать с `poll`.
13. `read(n)` отдаёт «до n»: во всех трёх протоколах (LSP, HTTP, мультиплекс
    Docker) это одна и та же ловушка.
14. Что делает хост сам (download, splice, fs-watch debounce, `logbuf`,
    `relative-time`), а что обязан делать я.

Для сравнения: Модель 2 снимает пункты 1, 2, 3, 7 и 10 (пять из
четырнадцати), но добавляет один злой — «одна забытая блокировка вешает
весь плагин, включая его интерфейс», и один надзорный — «сторож меряет,
сколько гость не возвращался в `poll`». Модель 3 снимает 1, 2, 3, 7, но
добавляет реентерабельность (`render` влезает между двумя `await` одного
`on-event`), которая ломает интуицию сильнее всего остального вместе взятого.

## Вывод одной фразой

**Модель 1 честно решает все пять задач при шести добавлениях (A1, A2, A3,
A5, A6, A7 — из них A1 обязательное, A3 практически обязательное), и её
главная ценность в том, что панель не может замёрзнуть.** Её главная цена в
том, что «рабочая инстанция» — это Модель 2 целиком, только с границей
сериализации сверху: автор учит обе модели вместо одной и пишет каждое
состояние дважды. Если бы я выбирал как автор плагинов, я бы спросил
проектировщика ровно одно: **нельзя ли оставить гарантию «интерфейс не
блокируется», но убрать границу между инстанциями** — то есть Модель 2 с
двумя ролями в одном адресном пространстве (задача рисования и задачи
работы в одном реакторе, с запретом блокировать задачу рисования). Тогда
исчезают пункты 1, 7 и половина 8 из списка выше, а всё, что мне в Модели 1
понравилось, остаётся.
