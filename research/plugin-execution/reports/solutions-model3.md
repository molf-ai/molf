# Пять плагинов под Моделью 3 («нативный async компонентной модели»)

Автор: инженер, который пишет эти пять плагинов под Модель 3 и обязан их
сдать. Пишу как есть, включая то, где модель меня подводит.

---

## 0. Что я проверил в исходниках, прежде чем проектировать

Всё ниже — чтение кода, не запуск. Места указаны, чтобы можно было перепроверить.

**0.1. `wit_bindgen::spawn` — хендла нет, но задача переживает возврат экспорта.**
`wit-bindgen-0.51.0/src/rt/async_support/spawn.rs:44‑80`, докблок дословно:

> * Spawned tasks do not outlive the scope of the async computation they are
>   spawned within. For example with an async export function spawned tasks
>   will be polled within the context of that component-model async task.
> * There is no handle returned to the spawned task meaning that it cannot be
>   cancelled or monitored.
> * The task spawned here is executed *concurrently*, not in *parallel*.

И там же: «this can be used to express execution-after-returning in the
component model». Подтверждается в `async_support.rs:100‑103`: «we won't tell
the host the task is done until this is drained and `waitables` is empty», а
результат экспорта отдаётся раньше — через `task.return`
(`wit-bindgen-rust-0.51.0/src/bindgen.rs:857‑866`).

**Вывод, на котором стоит вся моя раскладка:** `async fn init()` может
породить десяток фоновых задач, вернуть управление хосту за микросекунды — и
задачи будут жить и опрашиваться дальше, в рамках той же компонентной задачи.
Это и есть «плагин живёт между вызовами». Обратная сторона: они живут
*ровно до смерти инстанции* и ни хост, ни автор не могут их снять снаружи.

**0.2. Внутри гостя отмена импорта РАБОТАЕТ.** Дроп future вызова импорта
вызывает `subtask.cancel`: `waitable.rs:459‑472` (`Drop for WaitableOperation`
→ `cancel()`), `waitable.rs:420‑441` («the appropriate cancellation intrinsic
… is invoked», синхронно), `subtask.rs:170‑200` — коды
`STATUS_STARTED_CANCELLED` / `STATUS_RETURNED_CANCELLED` и корректный возврат
владения параметрами. С хостовой стороны это ловится:
`wasmtime-48.0.1/src/runtime/component/concurrent.rs:4642‑4644` —
`HostTaskState::CalleeRunning(JoinHandle)`, «used to cancel it if the guest
requests cancellation».

**Следствие: `select(операция, timer.sleep(ms))` в госте — настоящий таймаут
с настоящей отменой.** Проигравшая ветка дропается, subtask отменяется, хост
абортит свою задачу. Это единственный работающий таймаут в Модели 3, и он
внутри гостя, а не у хоста.

**0.3. Снаружи отмена НЕ работает — и здесь надо поправить `models.md`.**
`wasmtime-48.0.1/src/runtime/component/concurrent/func.rs:51‑58`:

> Cancelling an async task created via `call_concurrent`, at this time, is only
> possible by dropping the store that the computation runs within. … Hard-
> cancelling a task will only ever be possible by dropping the entire store and
> it is not possible to remove just one task from a store.

и `func.rs:64‑70`:

> If the future created by this function is dropped it does not cancel the
> in-progress execution of the wasm task. Dropping the future relinquishes the
> host's ability to learn about the result of the task but the task will still
> progress and invoke callbacks and such until completion.

> ⚠️ В `models.md` про Модель 3 написано: «Отмена: дроп future вызова хостом,
> инстанция живёт дальше (проверено)». Проверено, судя по всему, только
> второе — что инстанция выживает. Первое неверно: **задача не отменяется**,
> она продолжает крутиться, звать колбэки и жечь ресурсы, а хост просто
> перестаёт знать её результат. Для Моделей 1 и 2 замер «убийство зависшего
> за 50 мс» корректен (там дроп future убивает инстанцию/поколение). Для
> Модели 3 он про другое. Это надо перепроверить спайком, прежде чем на нём
> что-то строить.

**0.4. Таймаут на стороне хоста ненадёжен — прямо в докблоке.**
`concurrent.rs:1117‑1150`:

> A canonical example of this is when the `fun` provided to this function
> attempts to set a timeout for an invocation of a wasm function… At this time
> this setup will not always work and the timeout may not reliably fire. …
> This effectively means that it's not possible to reliably perform a "select"
> operation within the `fun` closure, which timeouts for example are based on.
> … In the meantime it's recommended to apply timeouts or such to the entire
> `run_concurrent` call itself rather than internally. (#11869, #11870)

Итого надзор в Модели 3: **единственный доступный хосту рычаг — убить весь
стор, то есть весь плагин со всеми его окнами, процессами и задачами.**
Ни таймаута на вызов, ни снятия одной задачи.

**0.5. Гость может сам делать пары `future`/`stream`.**
`wit-bindgen-rust-0.51.0/src/lib.rs:495‑525` генерирует в госте
`wit_future::new::<T>(default)` и `wit_stream::new::<T>()` для любого типа,
который встречается в WIT плагина. Отдельно есть `UnitStreamOps::new()` —
пара `stream<()>` без всякого WIT (`unit_stream.rs:32‑37`, под фичей
`inter-task-wakeup`).

**Следствие: у меня есть cancel-token, которого «нет».** Отменить задачу без
хендла нельзя, но можно отдать ей *читающий конец* стрима и держать пишущий
у себя. Дропнул писателя → у задачи чтение вернуло `Dropped` → задача вышла
сама. Это работает через waitable-множество компонентной модели, то есть
через хост, то есть надёжно будит спящую задачу. Вся моя дисциплина
фоновых задач построена на этом.

**0.6. Межзадачные каналы `futures` — паника, а не ошибка.**
`inter_task_wakeup_disabled.rs:6‑19`: задача, которая уснула в ожидании
*только* Rust-событий (например `futures::channel::oneshot` из соседней
задачи), получает

> Rust task cannot sleep waiting only on Rust-originating events unless the
> `wit-bindgen` crate is compiled with the `inter-task-wakeup` feature enabled.

— то есть `assert!` в рантайме. Либо фича включена, либо любая межзадачная
коммуникация идёт только через `stream`/`future` компонентной модели.

**0.7. Есть backpressure.** `async_support.rs:630‑653`: `backpressure_inc()` /
`backpressure_dec()` — гость говорит хосту «не начинай мне новых задач».
Это штатное средство против реентерабельности в опасном окне, и я им
пользуюсь.

**0.8. p2-крейт держит стор.** Подтверждаю по устройству: p2-импорты
лоуерятся синхронно (`poll_and_block`, см. `HostTaskState` там же,
`concurrent.rs:4646‑4652`), пока такой импорт не вернулся — стор занят. То
есть `wstd`, `waki`, `std::net`, `std::fs` внутри Модели 3 убивают ровно то,
ради чего Модель 3 берут. **Практическое правило для всех пяти задач: любое
ожидание идёт либо через наши `async`-импорты, либо через `wasi:*@0.3`.
Никаких привычных крейтов.**

---

## 1. Каркас SDK, общий для всех пяти задач

Чтобы пять раз не повторять одно и то же, привожу каркас один раз. В задачах
он используется как данность.

```rust
//! molf-sdk: каркас под Модель 3. Гость однопоточный, все задачи в одной
//! компонентной инстанции, реентерабельность есть.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use futures::future::{self, Either};
use std::pin::pin;

// ---------------------------------------------------------------- состояние

thread_local! {
    static RT: RefCell<Runtime> = RefCell::new(Runtime::new());
}

/// ЕДИНСТВЕННЫЙ способ трогать состояние. `f` синхронная: в неё физически
/// нельзя протащить `.await`, потому что это не async-замыкание. Именно это
/// и защищает от `BorrowMutError` при реентерабельном входе хоста.
fn with<R>(f: impl FnOnce(&mut Runtime) -> R) -> R {
    RT.with(|c| f(&mut c.borrow_mut()))
}

// ------------------------------------------------------- отмена без хендла

/// Пишущий конец живёт у владельца задачи; дроп = сигнал «умри».
struct CancelTx(Option<wit_stream::StreamWriter<u8>>);
/// Читающий конец уезжает в задачу.
struct CancelRx(wit_stream::StreamReader<u8>);

fn cancel_pair() -> (CancelTx, CancelRx) {
    let (w, r) = wit_stream::new::<u8>();   // генерится bindgen'ом, см. 0.5
    (CancelTx(Some(w)), CancelRx(r))
}

impl CancelTx {
    fn cancel(mut self) { self.0.take(); }  // дроп писателя = сигнал
}
impl CancelRx {
    /// Возвращается, когда писателя дропнули (код `Dropped`).
    async fn cancelled(&mut self) {
        let _ = self.0.read(vec![0u8; 1]).await;   // сигнатура упрощена
    }
}

// ------------------------------------------------------- задачи с реестром

#[derive(Hash, PartialEq, Eq, Clone, Debug)]
enum TaskKey {
    LspReader(WorktreeId), LspWatch(WorktreeId), LspShutdown(WorktreeId),
    Download(String), Poller, DeviceFlow, Scheduler, Runner(TaskId),
    DockerEvents(Gen), DockerLogs(ContainerId), DockerStats(ContainerId),
    Painter, Ticker, HttpReq(ReqId),
}

/// Единственная точка порождения фоновых задач. Токен кладётся в реестр
/// СИНХРОННО, до первого await, иначе «стоп» может прийти раньше токена.
fn spawn_tracked(key: TaskKey, body: impl Future<Output = ()> + 'static) {
    let (tx, mut rx) = cancel_pair();
    let old = with(|rt| rt.tasks.insert(key.clone(), tx));
    if let Some(old) = old { old.cancel(); }   // идемпотентность: не плодим дубли

    wit_bindgen::spawn(async move {
        // select: тело против сигнала отмены. Проигравшая ветка дропается,
        // её висящий импорт отменяется через subtask.cancel (см. 0.2).
        let _ = future::select(pin!(body), pin!(rx.cancelled())).await;
        with(|rt| { rt.tasks.remove(&key); });
    });
}

fn stop_task(key: &TaskKey) {
    if let Some(tx) = with(|rt| rt.tasks.remove(key)) { tx.cancel(); }
}

// --------------------------------------------------------------- таймауты

/// Настоящий таймаут: проигравшая ветка дропается → subtask.cancel.
/// Работает ТОЛЬКО если `fut` целиком состоит из async-импортов WIT.
/// Если внутри p2-крейт — таймер не выстрелит, стор занят (0.8).
async fn timeout<T>(ms: u32, fut: impl Future<Output = T>) -> Option<T> {
    match future::select(pin!(fut), pin!(timer::sleep(ms))).await {
        Either::Left((v, _)) => Some(v),
        Either::Right(_)     => None,
    }
}

// --------------------------------------------------------- поколения

/// Любая долгая работа помечается поколением ресурса, к которому относится.
/// После КАЖДОГО await проверяем, что поколение не сменилось: между двумя
/// await'ами хост мог провести перенастройку из другого окна.
#[derive(Copy, Clone, PartialEq, Debug)]
struct Gen(u64);

macro_rules! still_current {
    ($rt:ident, $field:ident, $gen:expr) => {
        if with(|rt| rt.$field) != $gen { return; }
    };
}

// ---------------------------------------------------- перерисовка с коалесингом

/// НИКОГДА не зовём invalidate из цикла чтения. Ставим грязный флаг;
/// одна задача-пейнтер раз в 16 мс дёргает хост.  (Добавление: ui.invalidate.)
fn mark_dirty(k: ViewKey) { with(|rt| { rt.dirty.insert(k); }); }

async fn painter() {
    loop {
        timer::sleep(16).await;
        let dirty: Vec<ViewKey> = with(|rt| rt.dirty.drain().collect());
        if !dirty.is_empty() { ui::invalidate(&dirty).await; }
    }
}

// ------------------------------------------------------------- экспорты

impl Guest for Plugin {
    /// Зовётся хостом один раз при старте плагина. Возвращается сразу;
    /// порождённые задачи живут дальше (0.1) — это и есть «жизнь плагина».
    async fn init(cfg: Config) -> Result<(), String> {
        with(|rt| rt.config = cfg);
        spawn_tracked(TaskKey::Painter, painter());
        // ... задачи конкретного плагина
        Ok(())
    }

    /// Реентерабельный: может войти между двумя await другого on_event.
    async fn on_event(ev: Event) { /* см. задачи */ }

    /// Тоже реентерабельный, но ДОЛЖЕН быть синхронным по сути:
    /// ни одного await, только чтение модели. Тогда он не может увидеть
    /// разорванное состояние — модель между await'ами всегда согласована.
    async fn render(view: ViewKey) -> Snapshot {
        with(|rt| rt.build_snapshot(view))
    }
}
```

**Четыре правила, которые я держу во всех пяти плагинах:**

1. Мутация состояния — только внутри `with(|rt| …)`, синхронно, без `await`.
2. Переход состояния, который защищает от двойного запуска
   («не запущено → запускается»), делается **до первого await**, синхронно.
3. Фоновая задача порождается только через `spawn_tracked`, у неё всегда есть
   ключ и cancel-token.
4. Любое ожидание — через async-импорт WIT. Привычные крейты запрещены.

---

# Задача 1. `lsp-diag` — диагностики LSP с автоустановкой сервера

## 1.1. Раскладка

**Экспорты (все `async`):** `init(config)`, `on-event(event)`,
`render(view-key) -> snapshot`.

**Импорты, которые я жду (`async` в WIT):** `download.download` +
`progress-stream`, `process.spawn` (ресурс с `stdin: output-stream`,
`stdout/stderr: input-stream` в терминах `wasi:io@0.3`), `fs-watch.watch`,
`config.changes`, `sessions.send-text`, `window.notify`,
`window.set-status-item`, `timer.sleep`, `ui.invalidate` (добавление).

**Три уровня владения:**

| уровень | ключ | что владеет | время жизни |
|---|---|---|---|
| runtime | — | карта серверов, карта `ViewState`, реестр задач, факт «бинарник скачан» | вся инстанция |
| server | путь worktree | ресурс процесса, задача-читатель stdout, задача fs-watch, дерево диагностик, backoff, поколение | пока rc > 0 либо grace 60 с |
| view | стабильный `key` представления (не `ViewId` — он эфемерный, спека PL22/PL23) | фильтр по уровню, текст поиска, свёрнутые узлы, выбранная строка | пока открыто; переживает reconnect по `key` |

Сервер **не** принадлежит представлению. Два окна на одном worktree берут
один `Rc<ServerState>` и поднимают rc до 2. Закрытие последнего представления
не гасит сервер, а заводит `TaskKey::LspShutdown(wt)` со сном 60 с; открытие
нового представления на том же worktree делает `stop_task` — и таймер
умирает, не дойдя до `kill`.

**Изоляция при реентерабельности.** Опасное место ровно одно: задача-читатель
stdout между двумя `read().await` держит частично разобранное сообщение. Оно
живёт в локальной переменной задачи, а не в модели; в модель попадает уже
готовый набор диагностик, одним синхронным `with(...)`. `render` поэтому не
может увидеть полуразобранный JSON.

**Фоновые задачи (все под `init`, кроме download):**

| задача | сколько | что делает | чем гасится |
|---|---|---|---|
| `Painter` | 1 | коалесинг перерисовок, 16 мс | всегда жива |
| `LspReader(wt)` | 1 на worktree | читает stdout, фрейминг `Content-Length`, разбор `publishDiagnostics` | `stop_task` при гашении сервера |
| `LspWatch(wt)` | 1 на worktree | `fs-watch` → `didChange` | вместе с сервером |
| `LspShutdown(wt)` | 0..1 | 60 с grace, потом гасит сервер | `stop_task` при новом открытии |
| `Download(id)` | 0..1 | качает, проверяет sha256, распаковывает | кнопка Cancel → `stop_task` |

**Reconnect окна.** Представления соединения гибнут, клиент открывает их
заново по тому же `key` (спека, PL23). `ViewState` живёт в runtime по `key`
с TTL 5 минут, поэтому фильтр и свёрнутые узлы восстанавливаются как были.
Сервер не замечает reconnect вообще: 60 с grace покрывает переподключение.

**Перезапуск плагина (новый код).** Бинарник и `state.json`
(`{version, sha256, path}`) лежат в папке данных → не перекачиваем. А вот
процесс LSP умирает: по `models.md` процесс принадлежит владельцу
(`runtime|view`) и умирает с ним, а новая инстанция — это новый runtime.
Цена: 2–5 с на повторный `initialize`. Это оговорка, а не провал.

**Перезапуск демона.** Всё с нуля, бинарник на диске цел, картина
восстанавливается за один `initialize`.

**Три окна, два worktree.** Окна 1 и 2 → worktree A, окно 3 → worktree B.
Серверов ровно 2, rc {A: 2, B: 1}. Три `ViewState` с независимыми фильтрами.
Счётчик ошибок в полосе состояния — `window.set-status-item(view, text)`, для
каждого представления свой текст: у 1 и 2 одинаковый (один worktree), у 3 свой.

**Числа.** Архив 40–200 МБ идёт мимо памяти гостя (`download` — байты у
хоста), гость читает только прогресс. Прогресс-стрим дросселирую до одного
события на 1 % или на 200 мс — 100 событий вместо 200 000. `rust-analyzer`
на большом проекте шлёт `publishDiagnostics` пачками по 10–50 в секунду в
момент пересборки; читаю чанками по 64 КБ, лимит на одно сообщение 4 МБ.

## 1.2. Код

```rust
// ======================================================== состояние сервера

struct ServerState {
    wt: WorktreeId,
    rc: u32,                       // сколько представлений держат
    gen: Gen,                      // растёт на каждый перезапуск/переконфиг
    proc: Option<process::Child>,  // ресурс, владеет pid
    stdin: Option<process::OutputStream>,
    diags: BTreeMap<FileId, Vec<Diagnostic>>,
    status: ServerStatus,          // Starting | Ready | Restarting{in_s} | Failed{msg}
    restarts: u32,                 // 0..5
    pending: HashMap<ReqId, ()>,
}

// ============================================ 1. установка с прогрессом

async fn ensure_binary(view: ViewKey) -> Result<PathBuf, String> {
    // (а) путь из настроек — не качаем вообще
    if let Some(p) = with(|rt| rt.config.server_path.clone()) { return Ok(p.into()); }
    // (б) уже скачано и sha совпала — не качаем
    if let Some(st) = read_state_json() {
        if st.version == with(|rt| rt.wanted_version.clone()) { return Ok(st.path); }
    }

    // (в) узнаём платформу и последний релиз
    let plat = platform::current();                   // импорт-добавление, см. 1.3
    let rel: Release = http_json(&format!(
        "https://api.github.com/repos/{}/releases/latest",
        with(|rt| rt.config.repo.clone()))).await?;
    let asset = rel.pick_asset(&plat).ok_or("no asset for this platform")?;
    let sha   = http_text(&asset.sha_url).await?.split_whitespace().next().unwrap().to_string();

    // (г) СИНХРОННЫЙ переход состояния до первого await — защита от
    //     двойного нажатия «Install» из двух окон.
    let started = with(|rt| {
        if rt.install.is_some() { false } else {
            rt.install = Some(Install { total: asset.size, done: 0, cancelling: false });
            true
        }
    });
    if !started { return Err("install already running".into()); }

    let dest = data_dir().join(&asset.name);
    spawn_tracked(TaskKey::Download(asset.name.clone()), async move {
        let dl = download::download(&asset.url, &dest, Unpack::from(&asset.name), Some(&sha)).await;
        let mut dl = match dl {
            Ok(d)  => d,
            Err(e) => { with(|rt| rt.install_failed(e.to_string())); return; }
        };
        let mut prog = dl.progress_stream();
        let mut last_paint = 0u64;
        loop {
            // Дроп этой ветки при отмене (spawn_tracked::select) отменит
            // subtask чтения и уронит ресурс download — хост прервёт закачку
            // и подчистит частичный файл.
            match prog.read().await {
                Some(ev) => {
                    with(|rt| rt.install.as_mut().map(|i| i.done = ev.bytes));
                    if ev.bytes - last_paint > ev.total / 100 {   // дроссель: 100 кадров
                        last_paint = ev.bytes;
                        mark_dirty(view.clone());
                    }
                }
                None => break,   // поток закончился — закачка завершена
            }
        }
        match dl.finish().await {           // здесь хост уже проверил sha256
            Ok(path) => {
                process::make_executable(&path).await.ok();
                write_state_json(&StateJson { version: rel.tag, sha256: sha, path: path.clone() });
                with(|rt| { rt.install = None; rt.binary = Some(path); });
                restart_all_servers().await;
            }
            Err(e) => with(|rt| rt.install_failed(e.to_string())),
        }
        mark_dirty(view);
    });
    Err("installing".into())     // панель покажет прогресс
}

// ==================================== 2. долгоживущий сервер и JSON-RPC

async fn start_server(wt: WorktreeId) {
    let bin = match ensure_binary(view_of(&wt)).await { Ok(b) => b, Err(_) => return };
    let gen = with(|rt| { let s = rt.servers.get_mut(&wt).unwrap(); s.gen.0 += 1; s.gen });

    let child = process::spawn(process::Spec {
        command: bin, cwd: wt.path(), env: lsp_env(),
        stdin: Pipe::Piped, stdout: Pipe::Stream, stderr: Pipe::Stream,
        owner: Owner::Runtime,
    }).await;
    let mut child = match child {
        Ok(c) => c,
        Err(e) => { with(|rt| rt.fail(&wt, e.to_string())); return; }
    };
    let stdout = child.take_stdout();
    with(|rt| { let s = rt.servers.get_mut(&wt).unwrap();
                s.stdin = Some(child.take_stdin()); s.proc = Some(child);
                s.status = ServerStatus::Starting; });

    spawn_tracked(TaskKey::LspReader(wt.clone()), reader(wt.clone(), gen, stdout));
    spawn_tracked(TaskKey::LspWatch(wt.clone()),  watcher(wt.clone(), gen));

    // initialize с настоящим таймаутом: проигравшая ветка дропается,
    // subtask отменяется (см. 0.2).
    match timeout(20_000, rpc_call(&wt, "initialize", init_params(&wt))).await {
        Some(Ok(_)) => {
            rpc_notify(&wt, "initialized", json!({})).await;
            with(|rt| { rt.servers.get_mut(&wt).unwrap().status = ServerStatus::Ready;
                        rt.servers.get_mut(&wt).unwrap().restarts = 0; });
        }
        Some(Err(e)) => schedule_restart(wt, gen, e.to_string()).await,
        None         => schedule_restart(wt, gen, "initialize timed out (20 s)".into()).await,
    }
    repaint_worktree(&wt);
}

/// Читатель stdout: фрейминг Content-Length. Частично разобранное сообщение
/// живёт ЗДЕСЬ, в локальном буфере, а не в модели — поэтому реентерабельный
/// render никогда не видит полсообщения.
async fn reader(wt: WorktreeId, gen: Gen, mut out: process::InputStream) {
    let mut buf = Vec::<u8>::with_capacity(64 * 1024);
    loop {
        let chunk = match out.read(64 * 1024).await {
            Ok(c) if !c.is_empty() => c,
            _ => break,                       // EOF или ошибка = сервер упал
        };
        buf.extend_from_slice(&chunk);
        while let Some((msg, rest)) = split_framed(&buf, 4 * 1024 * 1024)? {
            buf = rest;
            // один синхронный заход в модель на сообщение
            with(|rt| {
                let Some(s) = rt.servers.get_mut(&wt) else { return };
                if s.gen != gen { return; }               // это старое поколение
                match parse(&msg) {
                    Msg::Diagnostics { file, items } => { s.diags.insert(file, items); }
                    Msg::Response { id, body }       => { s.pending.remove(&id); rt.inbox.push((id, body)); }
                    Msg::Other => {}
                }
            });
            mark_dirty_worktree(&wt);      // грязный флаг, НЕ перерисовка
        }
        if buf.len() > 4 * 1024 * 1024 { break; }   // защита от мусора
    }
    // Дошли сюда = поток кончился. Если это не мы его гасили — перезапуск.
    if with(|rt| rt.servers.get(&wt).map(|s| s.gen) == Some(gen)) {
        schedule_restart(wt, gen, "server exited".into()).await;
    }
}

// ============================================= 6. backoff и перезапуск

async fn schedule_restart(wt: WorktreeId, gen: Gen, why: String) {
    let n = with(|rt| {
        let Some(s) = rt.servers.get_mut(&wt) else { return None };
        if s.gen != gen { return None; }              // уже перезапустили
        s.restarts += 1; s.status = ServerStatus::Failed { msg: why.clone() };
        Some(s.restarts)
    });
    let Some(n) = n else { return };
    if n > 5 {
        with(|rt| rt.servers.get_mut(&wt).map(|s|
            s.status = ServerStatus::Dead { msg: why, button: "Restart" }));
        window::notify(&t!("lsp-server-dead", wt = wt.name())).await;
        repaint_worktree(&wt);
        return;
    }
    let delay = (1u32 << (n - 1)).min(60) * 1000;      // 1,2,4,8,16,32 → 60
    with(|rt| rt.servers.get_mut(&wt).map(|s| s.status = ServerStatus::Restarting { in_s: delay/1000 }));
    repaint_worktree(&wt);
    timer::sleep(delay).await;
    if with(|rt| rt.servers.get(&wt).map(|s| s.gen) == Some(gen)) {
        start_server(wt).await;                        // spawn_tracked заменит старые задачи
    }
}

// ============================= 4/7. представления, контекст, три окна

async fn on_event(ev: Event) {
    match ev {
        Event::ViewOpened { key, ctx } => {
            let wt = ctx.worktree;
            // синхронный переход: rc++ и отмена grace-таймера ДО await
            let need_start = with(|rt| {
                rt.views.insert(key.clone(), ViewState::restore_or_new(&key, &wt));
                let s = rt.servers.entry(wt.clone()).or_insert_with(|| ServerState::new(&wt));
                s.rc += 1;
                s.proc.is_none()
            });
            stop_task(&TaskKey::LspShutdown(wt.clone()));    // отменяем 60-с гашение
            if need_start { start_server(wt).await; }
        }
        Event::ViewClosed { key } => {
            let wt = with(|rt| {
                let v = rt.views.get_mut(&key).map(|v| { v.closed_at = now(); v.wt.clone() });
                if let Some(wt) = &v { rt.servers.get_mut(wt).map(|s| s.rc -= 1); }
                v
            });
            if let Some(wt) = wt {
                if with(|rt| rt.servers[&wt].rc == 0) {
                    // 60 с grace: reconnect окна укладывается в него с запасом
                    spawn_tracked(TaskKey::LspShutdown(wt.clone()), async move {
                        timer::sleep(60_000).await;
                        if with(|rt| rt.servers[&wt].rc == 0) { kill_server(&wt).await; }
                    });
                }
            }
        }
        Event::Action { view, id, fields, .. } => match id.as_str() {
            "open-in-editor" => {
                let (file, line) = with(|rt| rt.views[&view].selected.clone().unwrap());
                let ed = with(|rt| rt.config.editor.clone());   // "vim" | $EDITOR
                sessions::send_text(ctx_session(&view), &format!("{ed} +{line} {file}\n")).await.ok();
            }
            "cancel-install" => stop_task(&TaskKey::Download(with(|rt| rt.install_id()))),
            "restart"        => { let wt = with(|rt| rt.views[&view].wt.clone());
                                  with(|rt| rt.servers.get_mut(&wt).map(|s| s.restarts = 0));
                                  start_server(wt).await; }
            "install"        => { ensure_binary(view).await.ok(); }
            _ => {}
        },
        Event::FieldChanged { view, id, value, .. } => {
            with(|rt| rt.views.get_mut(&view).map(|v| v.set_filter(&id, value)));
            mark_dirty(view);                    // фильтр — чисто per-view
        }
        Event::ConfigChanged { .. } => {
            let old = with(|rt| rt.config.clone());
            let new = config::snapshot().await;
            with(|rt| rt.config = new.clone());
            if new.affects_server(&old) {        // путь, исключения, уровень
                for wt in with(|rt| rt.servers.keys().cloned().collect::<Vec<_>>()) {
                    start_server(wt).await;      // новое поколение, старые задачи сняты
                }
            }
            repaint_all();
        }
        _ => {}
    }
}

// ======================================================= render (синхронный)

async fn render(view: ViewKey) -> Snapshot {
    with(|rt| {
        let v = &rt.views[&view];
        let s = &rt.servers[&v.wt];
        let mut root = Stack::new();
        match &s.status {
            ServerStatus::Restarting { in_s } =>
                root.push(Text::warn(t!("lsp-restarting", secs = in_s))),
            ServerStatus::Dead { msg, .. } => {
                root.push(Text::err(msg));
                root.push(Button::new("restart", t!("lsp-restart")));
            }
            _ => {}
        }
        if let Some(i) = &rt.install {
            root.push(Progress::new(i.done, i.total));
            root.push(Button::new("cancel-install", t!("cancel")));
        }
        root.push(Row::new()
            .child(Field::new("filter", &v.filter))
            .child(Checkbox::new("err",  t!("level-error"), v.lvl_err))
            .child(Checkbox::new("warn", t!("level-warning"), v.lvl_warn)));
        let mut tree = Tree::new();
        for (file, items) in s.diags.iter() {
            let shown: Vec<_> = items.iter().filter(|d| v.passes(d)).collect();
            if shown.is_empty() { continue; }
            tree.node(file.key(), file.short(), v.expanded.contains(file),
                      shown.iter().map(|d| Row::action("open-in-editor", d.render())));
        }
        root.push(tree);
        Snapshot::new(root)
    })
}
```

## 1.3. По требованиям, пункт за пунктом

| № | требование | вердикт | комментарий |
|---|---|---|---|
| 1 | платформа, релиз с GitHub, 40–200 МБ с прогрессом, sha256, распаковка, +x, кнопка обновления | **выполнено** | байты идут мимо гостя (`molf:download`), sha считает хост; гость читает только прогресс-стрим. Нужен **импорт `platform.current() -> {os, arch, libc}`** — *добавление, общее* (нужно всем, кто качает бинарники: lsp, docker CLI, форматтеры) |
| 2 | долгоживущий процесс, JSON-RPC по stdio, `Content-Length`, один сервер на worktree, два окна делят, гашение через 60 с | **выполнено** | это ровно то, для чего Модель 3 хороша: `stream<u8>` в обе стороны, задача-читатель живёт под `init`, rc по представлениям, grace через `spawn_tracked` + `stop_task` |
| 3 | слежение за файлами | **выполнено**, выбор: `molf:fs-watch` | опрос раз в N с на дереве `rust-analyzer` — это `stat` по 20–50 тыс. файлов каждый цикл; на 1 с это заметный кусок ядра, на 5 с — задержка диагностик. `fs-watch` у хоста дешевле на порядки, дебаунс у хоста уже есть. Цена: новый импорт (он уже в списке `models.md`) и inotify-лимиты на Linux — при исчерпании хост обязан честно вернуть ошибку, а не тихо молчать |
| 4 | список с фильтром, дерево по файлам, клик → `send-text`, счётчик в полосе состояния | **выполнено** | `tree` + `field` + `checkbox` + `set-status-item` есть в словаре |
| 5 | настройки, перезапуск на лету | **выполнено** | `config.changes` → новое поколение → `spawn_tracked` вытесняет старые задачи |
| 6 | backoff 1…60, 5 раз, кнопка Restart, отмена скачивания, переживание перезагрузки плагина и демона | **выполнено с оговоркой** | всё, кроме одного: **перезагрузка плагина убивает запущенный сервер**, потому что процесс принадлежит инстанции. Скачанный бинарник переживает (диск). Цена — 2–5 с. Чтобы пережил и процесс, нужен владелец `daemon` у процесса и повторное присоединение по метке — это *добавление, частное и дорогое* (сироты при падении демона), я его не беру |
| 7 | три окна, два worktree, состояние не путается, серверов два | **выполнено** | сервер адресуется путём worktree, представление — стабильным `key`; `ViewId` не используется нигде как ключ |

## 1.4. Где автор ошибётся молча

1. **`borrow_mut` через `await`.** Самое частое:
   `let mut s = rt.borrow_mut(); s.diags = fetch().await;`. В одном окне это
   никогда не выстрелит — некому войти повторно. Со вторым окном `render`
   влезает между await'ами и получает `BorrowMutError` → паника → трап →
   **весь плагин умирает во всех трёх окнах**. Ошибка написана в понедельник,
   воспроизведена в пятницу у другого человека.
2. **Вторая задача-читатель на тот же stdout.** Автор порождает `reader` из
   `on_event(ViewOpened)` без реестра, думая «задача жила, пока жил вызов».
   Она живёт дальше (0.1). Второе окно на том же worktree → два читателя
   одного стрима → каждый получает половину чанков → фрейминг ломается, и
   выглядит это как «rust-analyzer шлёт битый JSON». `spawn_tracked` с
   ключом `LspReader(wt)` снимает предыдущую и лечит это конструктивно.
3. **Привычный крейт вместо потока.** `std::io::BufRead` поверх p2-обёртки
   или `wstd` — работает, тесты зелёные. И держит стор всё время чтения, то
   есть навсегда: `rust-analyzer` не закрывает stdout. Плагин перестаёт
   отвечать на что угодно, включая `render`, и выглядит это как «GPUI
   подвисает». Диагностируется только заглядыванием в то, какие импорты
   лоуерятся синхронно.
4. **Перерисовка на каждое сообщение.** `ui.invalidate` внутри цикла чтения:
   при пересборке — 50 снимков в секунду × 3 представления = 150 снимков,
   каждый с деревом на тысячу узлов. Пейнтер с дросселем 16 мс убирает это
   полностью, но без него всё *работает*, просто ест CPU — то есть тихо.

## 1.5. Что человек увидит

- **Зависший сервер** (процесс жив, на `initialize` не отвечает): через 20 с
  на панели `LSP server did not respond (20 s)`, статус `Restarting in 1 s`,
  дальше 2, 4, 8, 16, 32, 60. Интерфейс всё это время живой: список старых
  диагностик виден, фильтры работают, кнопки нажимаются. Это прямая заслуга
  Модели 3 — в блокирующей модели панель стояла бы.
- **Отмена скачивания**: прогресс замирает в течение одного цикла чтения
  (< 200 мс), появляется `Cancelled`, частичный файл удаляет хост (ресурс
  `download` дропнут). Кнопка «Install» снова активна.
- **Падение плагина** (паника в госте): все три окна одновременно показывают
  `Plugin lsp-diag crashed — restarting (2/3)`; LSP-процессы убиты вместе со
  стором, скачанный бинарник цел, через 2–5 с диагностики возвращаются.
  Три падения — плагин выключен, панель заменяется на текст ошибки с кнопкой
  «Enable».

---

# Задача 2. `gh-prs` — панель pull request'ов GitHub

## 2.1. Раскладка

**Экспорты:** те же три. **Импорты:** `wasi:http@0.3` (outgoing-handler,
потоковое тело, `async`), `wasi:random`, `wasi:clocks`, `molf:timer`,
`molf:secrets`, `molf:config`, `molf:window` (`notify`, `open-url`),
`molf:process` (для `git fetch`/`switch`), `wasi:filesystem` (папка данных),
`molf:ui.invalidate`.

**Ключевая раскладка данных — по репозиторию, а не по представлению:**

| уровень | ключ | содержимое |
|---|---|---|
| runtime | — | токен (в памяти, из `secrets`), кэш `repo → Vec<Pr>`, `etags: HashMap<Url, String>`, `rate: RateState`, `last_ok_at`, `backoff`, снимок для уведомлений |
| view | стабильный `key` | активная вкладка (`review/mine/all`), строка поиска, какие карточки раскрыты, черновик текста «request changes» |

Три окна на трёх проектах смотрят в **один** кэш; `render` фильтрует его по
`ctx.repo` представления, а вкладка «Все» не фильтрует. Сетевых запросов от
этого не становится больше: список тянется по организациям из настроек, а не
по репозиториям окон.

**Одна задача-поллер на весь плагин.** Не одна на представление — иначе три
окна дают тройной расход rate-limit. Поллер спит либо на таймере, либо (когда
все панели скрыты) **на чтении стрима-будильника**, то есть 0 запросов и 0
пробуждений:

```
visible_views пусто      → ждём только wake-стрим          (0 запросов/мин)
visible_views непусто    → select(timer.sleep(interval), wake)  (1 цикл/60 с)
появилось представление  → пишем в wake → немедленный тик
```

**Отмена всех висящих запросов.** Реестр `TaskKey::HttpReq(id)`. Закрытие
последнего представления → `cancel_all_http()` → дроп future каждого запроса
→ `subtask.cancel` → хост рвёт соединения (0.2). Это работает **только**
потому, что HTTP идёт через `wasi:http@0.3`; с `waki`/`wstd` не сработало бы
ничего, включая таймаут.

**Секрет.** `molf:secrets.set("gh-token", …)`. Обоснование выбора хранилища:
общий конфиг molf человек кладёт в dotfiles и синхронизирует — туда токен
нельзя; папка данных плагина читаема любым процессом пользователя, но так же
читаем и `~/.config/gh/hosts.yml`, которым все пользуются. Поэтому:
**keyring ОС как основной путь, файл `0600` в каталоге демона (не плагина)
как запасной**, ключ неймспейсится `plugins/gh-prs/*`, значение никогда не
попадает в снимок и никогда не логируется — хост обязан логировать
`secrets.get(key)` без значения. Плагин держит токен в памяти между
запросами; после перезапуска берёт из хранилища заново.

**Reconnect / перезапуск.** Кэш PR, ETag'и, снимок для уведомлений и
`last_ok_at` пишутся в папку данных (атомарно: временный файл + rename) —
переживают всё, включая перезапуск демона. Токен — в секретах. После
перезапуска панель мгновенно показывает последние данные с пометкой «N минут
назад», не дожидаясь сети.

**Числа.** 60-секундный цикл, 3 окна, 3 организации. Условные запросы с ETag:
304 не тратит квоту (GitHub REST). Это 60 запросов в час при лимите 5000 —
запас 80×. GraphQL-страницы по 50 PR, cursor; при 200 PR — 4 страницы, одна
на цикл (страницы 2–4 тянем только при явном скролле).

## 2.2. Код

```rust
// ================================================== политика одного запроса

struct RateState { remaining: u32, reset_at: u64, retry_after: Option<u32> }

async fn api(req: Req) -> Result<Resp, ApiErr> {
    // 0. rate-limit: сначала уважаем, потом стучимся
    if let Some(wait) = with(|rt| rt.rate.must_wait_ms()) {
        with(|rt| rt.banner = Some(t!("gh-rate-limited", secs = wait / 1000)));
        repaint_all();
        timer::sleep(wait).await;
        with(|rt| rt.banner = None);
    }

    let mut attempt = 0u32;
    loop {
        let id = with(|rt| rt.next_req_id());
        // таймаут: select с timer.sleep, проигравшая ветка дропается,
        // subtask.cancel рвёт соединение у хоста (0.2)
        let got = timeout(10_000, do_http(id, &req)).await;
        with(|rt| rt.inflight.remove(&id));

        match got {
            None => { /* таймаут */ }
            Some(Ok(r)) => {
                with(|rt| {
                    rt.rate.update(&r.headers);
                    rt.last_ok_at = now();
                    rt.backoff_ms = 0;
                    if let Some(e) = r.headers.get("etag") { rt.etags.insert(req.url.clone(), e.clone()); }
                });
                match r.status {
                    304 => return Err(ApiErr::NotModified),      // кэш актуален, квота цела
                    200..=299 => return Ok(r),
                    403 | 429 => {                               // вторичный лимит
                        let wait = r.retry_after_ms().unwrap_or(60_000);
                        with(|rt| rt.rate.retry_after = Some(wait / 1000));
                        timer::sleep(wait).await;
                    }
                    401 => { with(|rt| rt.token = None); return Err(ApiErr::Unauthorized); }
                    s if s >= 500 => { /* ретраим */ }
                    s => return Err(ApiErr::Http(s, r.text())),
                }
            }
            Some(Err(e)) => {                                    // транспорт: сети нет
                with(|rt| rt.offline = true);
            }
        }

        attempt += 1;
        if attempt > 3 { return Err(ApiErr::GaveUp); }
        // экспонента с джиттером: 1s,2s,4s ± 25 %
        let base = 1000u32 << (attempt - 1);
        let jitter = (random::u32() % (base / 2)) as i64 - (base / 4) as i64;
        timer::sleep((base as i64 + jitter).max(200) as u32).await;
    }
}

async fn do_http(id: ReqId, req: &Req) -> Result<Resp, TransportErr> {
    with(|rt| rt.inflight.insert(id));       // синхронно, ДО await
    let mut hdr = req.headers.clone();
    if let Some(t) = with(|rt| rt.token.clone()) { hdr.push(("authorization", format!("Bearer {t}"))); }
    if let Some(e) = with(|rt| rt.etags.get(&req.url).cloned()) { hdr.push(("if-none-match", e)); }
    wasi_http::send(req.method, &req.url, hdr, req.body.clone()).await   // async-импорт
}

/// Снять все висящие запросы. Дроп future → subtask.cancel → хост рвёт TCP.
fn cancel_all_http() {
    for id in with(|rt| rt.inflight.drain().collect::<Vec<_>>()) {
        stop_task(&TaskKey::HttpReq(id));
    }
}

// ================================================== 1. device flow

async fn device_flow(view: ViewKey) {
    // синхронный переход — защита от двух окон, нажавших «Sign in»
    if !with(|rt| { if rt.auth.is_some() { false } else { rt.auth = Some(Auth::Starting); true } }) { return; }

    spawn_tracked(TaskKey::DeviceFlow, async move {
        let host = with(|rt| rt.config.gh_host.clone());
        let r: DeviceCode = match post_form(&format!("https://{host}/login/device/code"),
                                            &[("client_id", CLIENT_ID), ("scope", "repo read:org")]).await {
            Ok(r) => r, Err(e) => { with(|rt| rt.auth = Some(Auth::Failed(e.to_string()))); return; }
        };
        with(|rt| rt.auth = Some(Auth::Pending {
            code: r.user_code.clone(), url: r.verification_uri.clone(),
            expires_at: now() + r.expires_in * 1000 }));
        mark_dirty(view.clone());
        window::open_url(&r.verification_uri).await.ok();   // кнопка в панели зовёт то же

        let mut interval = r.interval.max(5) * 1000;
        loop {
            timer::sleep(interval).await;
            if now() > with(|rt| rt.auth_expires()) {
                with(|rt| rt.auth = Some(Auth::Failed(t!("gh-device-expired"))));
                break;
            }
            match post_form(&format!("https://{host}/login/oauth/access_token"),
                            &[("client_id", CLIENT_ID), ("device_code", &r.device_code),
                              ("grant_type", "urn:ietf:params:oauth:grant-type:device_code")]).await {
                Ok(TokenResp::Ok { access_token }) => {
                    secrets::set("gh-token", &access_token).await.ok();  // сразу на диск/в keyring
                    with(|rt| { rt.token = Some(access_token); rt.auth = None; });
                    wake_poller();                                        // немедленный тик
                    break;
                }
                Ok(TokenResp::Pending)   => {}
                Ok(TokenResp::SlowDown)  => interval += 5000,             // как велит сервер
                Ok(TokenResp::Denied)    => { with(|rt| rt.auth = Some(Auth::Failed(t!("gh-denied")))); break; }
                Err(_)                   => interval = (interval * 2).min(60_000),
            }
            mark_dirty(view.clone());
        }
        mark_dirty(view);
    });
}

// ============================ 3/7. поллер: видимость, offline, backoff

fn wake_poller() { with(|rt| rt.wake.poke()); }   // запись в stream<u8>

async fn poller() {
    let mut wake = with(|rt| rt.wake.subscribe());
    loop {
        let visible = with(|rt| !rt.visible.is_empty());
        if !visible {
            // Панелей не видно: спим на будильнике. Ноль запросов, ноль
            // пробуждений. Просыпаемся только когда панель показали.
            wake.next().await;
            continue;
        }

        match refresh_all().await {
            Ok(()) => with(|rt| { rt.offline = false; rt.backoff_ms = 0; }),
            Err(_) => with(|rt| {
                rt.offline = true;
                // 1,2,4,…,600 с — ровно требование п.7
                rt.backoff_ms = if rt.backoff_ms == 0 { 1000 } else { (rt.backoff_ms * 2).min(600_000) };
            }),
        }
        repaint_all();

        let nap = with(|rt| if rt.offline { rt.backoff_ms } else { rt.config.interval_ms });
        // Просыпаемся раньше, если показали панель или человек нажал Refresh.
        let _ = future::select(pin!(timer::sleep(nap)), pin!(wake.next())).await;
    }
}

async fn refresh_all() -> Result<(), ApiErr> {
    let gen = with(|rt| { rt.refresh_gen.0 += 1; rt.refresh_gen });
    let orgs = with(|rt| rt.config.orgs.clone());
    let mut all = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let page = match graphql_prs(&orgs, cursor.as_deref()).await {
            Ok(p) => p,
            Err(ApiErr::NotModified) => return Ok(()),   // ETag сработал, квота цела
            Err(e) => return Err(e),
        };
        // ПОСЛЕ await проверяем поколение: пока шла страница, настройки могли
        // смениться из другого окна и уйти второй refresh.
        if with(|rt| rt.refresh_gen) != gen { return Ok(()); }
        all.extend(page.items);
        match page.next_cursor { Some(c) if all.len() < 200 => cursor = Some(c), _ => break }
    }

    // 5. уведомления: сравнение со снимком, который лежит на диске
    let prev = with(|rt| rt.prev_snapshot.clone());
    let mut notes = Vec::new();
    for pr in &all {
        let was = prev.get(&pr.id);
        if pr.i_am_reviewer && was.map_or(true, |p| !p.i_am_reviewer) {
            notes.push(t!("gh-review-requested", title = &pr.title));
        }
        if pr.mine && pr.ci == Ci::Failed && was.map_or(false, |p| p.ci != Ci::Failed) {
            notes.push(t!("gh-ci-failed", title = &pr.title));
        }
    }
    with(|rt| { rt.prs = index_by_repo(all.clone()); rt.prev_snapshot = snapshot_of(&all); });
    save_atomic("snapshot.json", &with(|rt| rt.prev_snapshot.clone()));  // переживает демона
    for n in notes { window::notify(&n).await.ok(); }
    Ok(())
}

// ==================================== 4. действия карточки

async fn on_action(view: ViewKey, id: &str, fields: Fields, row: Option<RowId>) {
    let pr = with(|rt| rt.pr_of(&view, row));
    match id {
        "approve" => { api(post(&pr.reviews_url(), json!({"event":"APPROVE"}))).await.ok(); wake_poller(); }
        "request-changes" => {
            let body = fields.get("review-text").unwrap_or_default();   // многострочное поле
            if body.trim().is_empty() { with(|rt| rt.toast(t!("gh-review-empty"))); return; }
            api(post(&pr.reviews_url(), json!({"event":"REQUEST_CHANGES","body":body}))).await.ok();
        }
        "merge" => {
            // подтверждение — вторым действием, а не диалогом: снимок данными
            if !with(|rt| rt.views[&view].confirm == Some(pr.id)) {
                with(|rt| rt.views.get_mut(&view).unwrap().confirm = Some(pr.id));
                mark_dirty(view); return;
            }
            api(put(&pr.merge_url(), json!({"merge_method":"squash"}))).await.ok();
            with(|rt| rt.views.get_mut(&view).unwrap().confirm = None);
        }
        "checkout" => {
            let cwd = with(|rt| rt.views[&view].ctx.worktree.path());
            // два процесса подряд, с таймаутом на каждый
            if timeout(30_000, process::run("git", &["fetch", "origin", &pr.head_ref], &cwd)).await.is_none() {
                with(|rt| rt.toast(t!("gh-fetch-timeout"))); return;
            }
            process::run("git", &["switch", &pr.head_ref], &cwd).await.ok();
        }
        "open-browser" => { window::open_url(&pr.html_url).await.ok(); }
        _ => {}
    }
}

// ==================================== события представлений

async fn on_event(ev: Event) {
    match ev {
        Event::ViewVisible { key }  => { with(|rt| { rt.visible.insert(key); }); wake_poller(); }
        Event::ViewHidden  { key }  => { with(|rt| { rt.visible.remove(&key); }); }
        Event::ViewClosed  { key }  => {
            let last = with(|rt| { rt.views.remove(&key); rt.visible.remove(&key); rt.views.is_empty() });
            if last { cancel_all_http(); }          // п.2: снять все висящие
        }
        Event::ConfigChanged { .. } => {
            with(|rt| rt.config = /* новые */ ());
            with(|rt| rt.etags.clear());            // GH_HOST сменился — ETag'и чужие
            wake_poller();
        }
        _ => {}
    }
}
```

## 2.3. По требованиям, пункт за пунктом

| № | требование | вердикт | комментарий |
|---|---|---|---|
| 1 | device flow, `open-url`, опрос с `interval`/`slow_down`, токен секретом | **выполнено** | `window.open-url` — лучше, чем `xdg-open` процессом: на macOS это `open`, на Linux `xdg-open` может отсутствовать, а у хоста уже есть правильный путь и он один на все плагины. Хранилище: keyring / файл `0600` у демона, обоснование в 2.1 |
| 2 | REST+GraphQL, cursor, ETag, rate-limit, `Retry-After`, таймауты, 3 ретрая с джиттером, отмена висящих | **выполнено** | таймаут и отмена — настоящие (0.2), но **только через `wasi:http@0.3`**. Возьмёт автор `waki` — потеряет и то и другое и вдобавок заморозит плагин |
| 3 | обновление раз в 60 с только при видимой панели, стоп при скрытии, тик при показе | **выполнено** | одна задача на плагин, не на представление; сон на стриме-будильнике вместо опроса флага |
| 4 | вкладки, поиск, раскрывающаяся карточка, approve / request changes / merge с подтверждением / checkout / браузер | **выполнено** | подтверждение делаю двухшаговым действием в снимке (нет модалок в словаре UI) — это честнее для модели «интерфейс данными» |
| 5 | уведомления по сравнению со снимком, снимок переживает перезапуск демона | **выполнено** | `snapshot.json`, атомарная запись |
| 6 | настройки интервал/организации/`GH_HOST`; три окна, разные репо, фильтр по контексту, «Все» без фильтра | **выполнено с оговоркой** | оговорка про `GH_HOST`: **allowlist доменов в манифесте статический, а хост Enterprise берётся из настроек**. Нужно добавление — манифест объявляет `network.hosts-from-config: ["plugins.gh-prs.gh-host"]`, хост подставляет значение и показывает его человеку при включении плагина. *Общее*: та же дырка у Docker (`DOCKER_HOST`), у зеркал LSP, у корпоративных реестров. Без него Enterprise не работает вообще |
| 7 | offline: последние данные + «N минут назад», backoff до 10 мин, самовосстановление | **выполнено** | `last_ok_at` на диске, backoff в поллере, восстановление — по первому успешному тику |

**Новые импорты/узлы:** `network.hosts-from-config` в манифесте (*общее*),
`ui.invalidate` (*общее*, уже введён в задаче 1). Больше ничего.

## 2.4. Где автор ошибётся молча

1. **Два `refresh` внахлёст.** Человек нажал «Refresh» в окне 1, а через
   200 мс сработал таймер поллера. В Модели 3 это **действительно два
   одновременных прохода** по одной модели — не гипотетически, а каждый раз.
   Без `refresh_gen`, проверяемого *после* каждого `await`, второй проход
   затирает результат первого, и в панели периодически мигает старый список.
   Ошибка невоспроизводимая и выглядит как «GitHub отдаёт устаревшее».
2. **`futures::channel::oneshot` между задачами.** Автору естественно связать
   `on_event` и поллер каналом из `futures`. Это **паника в рантайме** с
   текстом про фичу `inter-task-wakeup` (0.6) — то есть трап, то есть смерть
   плагина. И обнаруживается она только когда задача реально уснёт на канале,
   то есть в редкий момент. Поэтому будильник у меня — `stream<u8>`
   компонентной модели, а не Rust-канал.
3. **Токен, попавший в снимок.** Автор кладёт `Text::new(&format!("token: {t}"))`
   при отладке и забывает. Снимок уходит по WebSocket в окно и, вероятно, в
   лог протокола. Лечится не дисциплиной, а тем, что `secrets.get` возвращает
   обёртку без `Display`/`Debug`.
4. **Задача device-flow, пережившая logout.** Хендла нет; без `spawn_tracked`
   она продолжает долбить токен-эндпоинт после того, как человек закрыл
   панель, вышел и передумал. Внешне — ничего, внутри — запрос раз в 5 с и
   лишний расход вторичного лимита, вплоть до 429 на настоящих запросах.

## 2.5. Что человек увидит

- **Зависший сервер** (GitHub принял соединение и молчит): через 10 с
  `Request timed out — retry 1/3`, панель работает, вкладки переключаются,
  старый список виден. После трёх попыток — `offline, last updated 4 minutes
  ago` и backoff 1 → 2 → 4 → … → 10 мин.
- **Отмена** (закрыли последнюю панель во время загрузки): соединения рвутся
  в течение одного цикла событий; никакого «фантомного» дозагруза, квота не
  тратится.
- **Падение плагина**: во всех окнах `gh-prs crashed`; после перезапуска
  панель **сразу** показывает список с диска с пометкой «N минут назад» и
  идёт обновляться. Повторно логиниться не надо — токен в секретах.

---

# Задача 3. `swarm` — оркестратор агентов по очереди задач

## 3.1. Раскладка

Здесь модель проверяется на главном: **плагин должен жить, когда на него
никто не смотрит.** Очередь крутится, агенты работают, панель закрыта.
Модель 3 это умеет буквально: задачи, порождённые из `init()`, продолжают
опрашиваться, пока жива инстанция (0.1).

**Одна задача-планировщик — это архитектурное решение, а не деталь.** Два
окна нажимают «Start» на одной задаче одновременно; реентерабельность
означает, что оба `on_event` реально идут параллельно. Если запуск делает
обработчик, нужна блокировка. Вместо этого обработчик только **меняет статус
в очереди синхронно** и будит планировщик; запускает всегда один планировщик,
последовательно. Гонки нет по построению.

```
on_event(action=start)  ──синхронно──> queue[i].state = Queued ──> wake_scheduler()
                                                                       │
scheduler (одна задача) ──> пока running < max_parallel: взять Queued, запустить
                                                                       │
                                                              spawn_tracked(Runner(id))
```

**Владение:**

| уровень | содержимое |
|---|---|
| runtime | `Vec<Task>` (очередь), `max_parallel`, реестр `Runner(id)`, хвосты вывода (кольцо 20 строк на задачу — **один на всех**, п.7 задачи 4 в духе то же самое), `stuck`-состояния |
| view | активная карточка, черновики полей формы, состояние drag'а |

**Задача `Runner(id)`** владеет всей жизнью одной задачи очереди: создать
worktree, создать сессию, послать промпт, слушать события агента, слушать
хвост экрана, дождаться конца, посчитать diff. Отмена — `stop_task`, и все её
висящие импорты отменяются каскадом.

**Таймер «застрял» — один тикер на всё, не таймер на задачу.** 30-секундный
тикер сравнивает `waiting_since` у всех. При 20 задачах это 1 waitable вместо
20 и 2 пробуждения в минуту вместо 40.

**Живой вывод.** `sessions.screen-tail(session, 20) -> input-stream` из списка
импортов. Подписка одна на сессию, кольцо на 20 строк в runtime; два окна
читают одно кольцо. Дросселирую перерисовку общим пейнтером (16 мс).

**Переживание перезапуска демона — здесь честная дыра.** После рестарта
демона PTY-сессий нет: сессия молфа — это процесс в демоне, он умер вместе с
демоном. `sessions.list(filter)` вернёт пусто. Поэтому восстановление такое:
очередь с диска, задачи в состоянии `Running` переводятся в `Interrupted`,
worktree на месте, в карточке кнопка «Resume» (перезапустить агента в том же
worktree с тем же промптом). Требование «плагин находит свои сессии по метке
и восстанавливает картину» выполняется **после перезапуска плагина**
(сессии живы, метки в имени) и **не выполняется после перезапуска демона** —
это свойство демона, а не модели исполнения.

**Перезапуск плагина.** Сессии принадлежат демону (я это прошу явно, см.
3.3), поэтому переживают. Плагин поднимается, читает `queue.json`, зовёт
`sessions.list(name_prefix = "swarm:")`, сопоставляет по `swarm:<task-id>`,
переподписывается на `agent-events` и `screen-tail`. Картина восстановлена
за один цикл, агенты не тронуты.

**Числа.** `max_parallel` 3, но очередь может быть на 50 задач. Живых
подписок: 3 × (agent-events + screen-tail) = 6 стримов, плюс тикер, плюс
пейнтер, плюс планировщик. Порядка 10 waitable — пустяк. Хвост экрана: агент
печатает бодро, 200 строк/с; кольцо на 20 строк, перерисовка 60 раз в с.

## 3.2. Код

```rust
// ============================================ модель очереди

#[derive(Clone, Serialize, Deserialize)]
struct Task {
    id: TaskId, title: String, prompt: String, branch: String,
    agent: Agent,                  // Claude | Codex | Aider
    worktree: WorktreeChoice,      // New | Current
    state: State,                  // Draft|Queued|Starting|Running|Waiting{since}|Stuck|Done{code}|Cancelled|Interrupted
    session: Option<SessionId>,
    wt_path: Option<PathBuf>,
    diff_stat: Option<String>,
    order: u32,
}

fn save_queue() {                              // после каждой мутации, с дебаунсом
    let q = with(|rt| rt.queue.clone());
    with(|rt| rt.queue_dirty = true);
    // фактическая запись — в задаче-пейнтере, чтобы не писать по 50 раз в секунду
}

// ============================================ 2. планировщик (ОДИН)

async fn scheduler() {
    let mut wake = with(|rt| rt.sched_wake.subscribe());
    loop {
        // Синхронный отбор: решение «что запускать» принимается целиком
        // внутри одного with(), без await — значит две копии решения
        // невозможны даже при реентерабельности.
        let to_start: Vec<TaskId> = with(|rt| {
            let running = rt.queue.iter().filter(|t| t.state.is_active()).count();
            let free = rt.config.max_parallel.saturating_sub(running);
            let mut picked = Vec::new();
            for t in rt.queue.iter_mut().filter(|t| t.state == State::Queued).take(free) {
                t.state = State::Starting;      // <-- переход ДО любого await
                picked.push(t.id);
            }
            picked
        });
        for id in to_start { spawn_tracked(TaskKey::Runner(id), runner(id)); }
        repaint_all();
        wake.next().await;                      // будят: действие, конец задачи, смена настроек
    }
}

fn wake_scheduler() { with(|rt| rt.sched_wake.poke()); }

// ============================================ жизнь одной задачи

async fn runner(id: TaskId) {
    let t = with(|rt| rt.task(id).clone());

    // (1) worktree
    let cwd = match t.worktree {
        WorktreeChoice::Current => with(|rt| rt.project_root.clone()),
        WorktreeChoice::New => {
            let path = with(|rt| rt.project_root.join(".swarm").join(&t.branch));
            let out = timeout(60_000, process::run(
                "git", &["worktree", "add", "-b", &t.branch, path.as_str()],
                &with(|rt| rt.project_root.clone()))).await;
            match out {
                Some(Ok(o)) if o.ok() => path,
                Some(Ok(o)) => { fail(id, o.stderr); return; }
                Some(Err(e)) => { fail(id, e.to_string()); return; }
                None => { fail(id, t!("swarm-worktree-timeout")); return; }
            }
        }
    };

    // (2) сессия с меткой в имени — по ней плагин себя находит после
    //     перезапуска СВОЕГО кода (сессии переживают плагин)
    let sid = match sessions::create(&cwd, &t.agent.command(), &format!("swarm:{}", t.id)).await {
        Ok(s) => s, Err(e) => { fail(id, e.to_string()); return; }
    };
    with(|rt| { let x = rt.task_mut(id); x.session = Some(sid); x.wt_path = Some(cwd.clone());
                x.state = State::Running; });
    save_queue();

    // (3) промпт. Пауза — чтобы агент успел напечатать приглашение.
    timer::sleep(800).await;
    sessions::send_text(sid, &format!("{}\n", t.prompt)).await.ok();

    // (4) две подписки одновременно — это и есть выигрыш Модели 3:
    //     обе крутятся в одной задаче, обе отменяются одним stop_task.
    let mut events = sessions::agent_events(sid).await;
    let mut tail   = sessions::screen_tail(sid, 20).await;
    loop {
        enum Which { Ev(AgentEvent), Line(String), End }
        let which = match future::select(pin!(events.next()), pin!(tail.next())).await {
            Either::Left((Some(e), _))  => Which::Ev(e),
            Either::Right((Some(l), _)) => Which::Line(l),
            _ => Which::End,
        };
        match which {
            Which::Ev(AgentEvent::Waiting) => {
                with(|rt| rt.task_mut(id).state = State::Waiting { since: now() });
            }
            Which::Ev(AgentEvent::Started) => {
                with(|rt| rt.task_mut(id).state = State::Running);
            }
            Which::Ev(AgentEvent::Done { code }) => {
                with(|rt| rt.task_mut(id).state = State::Done { code });
                break;
            }
            Which::Line(l) => { with(|rt| rt.tails.entry(id).or_default().push_ring(l, 20)); }
            Which::End => break,
        }
        mark_dirty_all();                        // грязный флаг, пейнтер сам решит
    }

    // (5) итог: diff --stat
    if let Some(wt) = with(|rt| rt.task(id).wt_path.clone()) {
        if let Some(Ok(o)) = timeout(20_000, process::run("git", &["diff", "--stat"], &wt)).await {
            with(|rt| rt.task_mut(id).diff_stat = Some(o.stdout_string()));
        }
    }
    save_queue();
    wake_scheduler();                            // освободился слот
}

// ============================================ 3. тикер «застрял» (ОДИН)

async fn stuck_ticker() {
    loop {
        timer::sleep(30_000).await;
        let newly: Vec<TaskId> = with(|rt| {
            let limit = rt.config.stuck_after_ms;      // 10 мин
            rt.queue.iter_mut().filter_map(|t| match t.state {
                State::Waiting { since } if now() - since > limit => {
                    t.state = State::Stuck; Some(t.id)
                }
                _ => None,
            }).collect()
        });
        for id in newly {
            window::notify(&t!("swarm-stuck", title = with(|rt| rt.task(id).title.clone()))).await.ok();
        }
        if !/* newly пусто */ false { repaint_all(); }
    }
}

// ============================================ 6. отмена

async fn cancel_task(id: TaskId) {
    // синхронно: снимаем раннер и помечаем состояние — до любого await
    let sid = with(|rt| { let t = rt.task_mut(id); t.state = State::Cancelling; t.session });
    stop_task(&TaskKey::Runner(id));      // дроп → каскадная отмена всех её импортов

    spawn_tracked(TaskKey::Runner(id), async move {     // короткоживущий «гаситель»
        if let Some(sid) = sid {
            sessions::send_signal(sid, Signal::Int).await.ok();      // Ctrl-C
            timer::sleep(5_000).await;
            sessions::close(sid).await.ok();                         // worktree НЕ трогаем
        }
        with(|rt| rt.task_mut(id).state = State::Cancelled);
        save_queue(); wake_scheduler(); repaint_all();
    });
}

async fn cancel_all() {
    let ids = with(|rt| rt.queue.iter().filter(|t| t.state.is_active()).map(|t| t.id).collect::<Vec<_>>());
    for id in ids { cancel_task(id).await; }
}

// ============================================ 5. два окна, свой фокус

async fn on_action(view: ViewKey, id: &str, fields: Fields, row: Option<RowId>) {
    match id {
        "reveal" => {
            // reveal адресуется ПРЕДСТАВЛЕНИЕМ, поэтому фокус едет в то окно,
            // из которого нажали. Никакой глобальной «активной сессии».
            let sid = with(|rt| rt.task(row.unwrap().into()).session).unwrap();
            window::reveal(Target::Session { view: view.clone(), session: sid }).await.ok();
        }
        "start"   => { with(|rt| rt.task_mut(row.into()).state = State::Queued); wake_scheduler(); }
        "stop"    => cancel_task(row.into()).await,
        "answer"  => {                                   // кнопка у «застрявшего»
            let sid = with(|rt| rt.task(row.into()).session).unwrap();
            let text = fields.get("answer").unwrap_or_default();
            sessions::send_text(sid, &format!("{text}\n")).await.ok();
            with(|rt| rt.task_mut(row.into()).state = State::Running);
        }
        "accept"  => {                                   // merge в основную ветку
            let (wt, br) = with(|rt| { let t = rt.task(row.into()); (t.wt_path.clone(), t.branch.clone()) });
            let root = with(|rt| rt.project_root.clone());
            if let Some(Ok(o)) = timeout(60_000, process::run("git", &["merge", "--no-ff", &br], &root)).await {
                if !o.ok() { with(|rt| rt.toast(o.stderr)); }
            }
        }
        "reject"  => {
            let wt = with(|rt| rt.task(row.into()).wt_path.clone()).unwrap();
            process::run("git", &["worktree", "remove", "--force", wt.as_str()],
                         &with(|rt| rt.project_root.clone())).await.ok();
        }
        "move-up" | "move-down" => {
            // правка порядка — синхронная, с проверкой ревизии контекста:
            // окно B могло видеть старый порядок
            with(|rt| rt.reorder(row.into(), id == "move-up", fields.revision()));
        }
        "export" => export_report().await,
        _ => {}
    }
    save_queue(); repaint_all();
}

// ============================================ 1. tasks.yaml + слежение

async fn yaml_watcher() {
    let root = with(|rt| rt.project_root.clone());
    let mut ev = fs_watch::watch(&root, &["tasks.yaml"]).await;
    loop {
        match ev.next().await { Some(_) => {}, None => break }
        match read_and_parse_yaml(&root.join("tasks.yaml")) {     // свой крейт, чистый Rust
            Ok(tasks) => { with(|rt| rt.merge_from_yaml(tasks)); wake_scheduler(); }
            Err(e)    => with(|rt| rt.yaml_error = Some(e.to_string())),
        }
        repaint_all();
    }
}

// ============================================ 7. отчёт

async fn export_report() {
    let md = with(|rt| render_markdown(&rt.queue));
    let path = with(|rt| rt.project_root.join("swarm-report.md"));
    // запись в КАТАЛОГ ПРОЕКТА, а не в папку данных — см. 3.3
    match fs::write_declared(&path, md.as_bytes()).await {
        Ok(()) => with(|rt| rt.toast(t!("swarm-report-saved", path = path.display()))),
        Err(e) => with(|rt| rt.toast(t!("swarm-report-failed", error = e.to_string()))),
    }
}

// ============================================ восстановление после старта

async fn init(cfg: Config) -> Result<(), String> {
    with(|rt| { rt.config = cfg; rt.queue = load_queue_from_disk(); });

    // Сессии переживают перезапуск плагина, но не демона.
    let live = sessions::list(Filter::NamePrefix("swarm:".into())).await.unwrap_or_default();
    let live: HashMap<TaskId, SessionId> = live.into_iter()
        .filter_map(|s| s.name.strip_prefix("swarm:").and_then(|i| i.parse().ok()).map(|i| (i, s.id)))
        .collect();
    let resume: Vec<TaskId> = with(|rt| {
        rt.queue.iter_mut().filter_map(|t| match (t.state, live.get(&t.id)) {
            (State::Running | State::Waiting { .. } | State::Starting, Some(sid)) => {
                t.session = Some(*sid); Some(t.id)          // агент жив — переподписываемся
            }
            (State::Running | State::Waiting { .. } | State::Starting, None) => {
                t.state = State::Interrupted; None          // демон перезапускался
            }
            _ => None,
        }).collect()
    });
    for id in resume { spawn_tracked(TaskKey::Runner(id), reattach(id)); }

    spawn_tracked(TaskKey::Painter, painter());
    spawn_tracked(TaskKey::Scheduler, scheduler());
    spawn_tracked(TaskKey::Ticker, stuck_ticker());
    spawn_tracked(TaskKey::YamlWatch, yaml_watcher());
    Ok(())
}
```

## 3.3. По требованиям, пункт за пунктом

| № | требование | вердикт | комментарий |
|---|---|---|---|
| 1 | `tasks.yaml` своим крейтом, слежение, форма (поля, правка, удаление, порядок) | **выполнено** | YAML — `serde_yaml`-подобный чистый Rust, ~250 КБ к весу; парсинг файла на 50 задач — доли миллисекунды, эпоха не сработает. Перетаскивание словарь UI не даёт — делаю кнопками вверх/вниз, как разрешено в задаче |
| 2 | `git worktree add`, `sessions.create`, `send-text`, `max_parallel`, очередь на диске переживает рестарт демона, поиск своих сессий | **выполнено частично** | очередь переживает всё (диск). Поиск сессий по метке работает после перезапуска **плагина**; после перезапуска **демона** сессий не существует — PTY умер вместе с демоном. Это ограничение демона, не Модели 3. Задачи получают `Interrupted` + кнопку «Resume», worktree на месте. Требую уточнения владения: **`sessions.create` должен создавать сессию с владельцем `daemon`, а не `runtime`** — иначе перезапуск плагина (новый код) убивает всех агентов. *Уточнение существующего импорта, общее* |
| 3 | статус по событиям агента + таймаут 10 мин, уведомление, кнопка «ответить», `git diff --stat`, «принять»/«отклонить» | **выполнено** | один тикер на всё; diff и merge — процессами с таймаутом |
| 4 | живой вывод, последние 20 строк | **выполнено**, импорт есть | `sessions.screen-tail(session, lines) -> input-stream` уже в списке `models.md`. Если бы его не было, минимальное добавление ровно такое: поток *уже отрисованных строк экрана*, а не сырого вывода — иначе плагину пришлось бы держать свой эмулятор терминала (ANSI, перенос, альтернативный экран), что абсурдно. Цена у хоста: снимок хвоста screen'а он и так делает для окна |
| 5 | две панели, одна очередь, действия из любого окна, `reveal` в своё окно | **выполнено** | `reveal` адресуется представлением; фокус едет туда, откуда нажали |
| 6 | остановка: Ctrl-C, через 5 с убить сессию, worktree оставить; отмена всей очереди; закрытие панели ничего не останавливает | **выполнено** | и последнее — центральное: задачи под `init`, а не под представлением. Модель 3 даёт это буквально |
| 7 | экспорт отчёта в Markdown в проект | **выполнено с добавлением** | папка данных плагина — preopen, а каталог проекта по умолчанию на чтение. Нужно **право `project-write` в манифесте с человеко-читаемым скоупом** (`write: ["*.md", ".swarm/**"]`) либо импорт `fs.write-with-prompt(path, bytes)`, который показывает подтверждение. *Общее*: любой плагин-генератор (отчёты, конфиги, snippets) упирается в то же |

**Новые импорты/узлы:** `project-write` в манифесте или
`fs.write-with-prompt` (*общее*); уточнение владельца у `sessions.create`
(*общее*). Всё остальное — из списка.

## 3.4. Где автор ошибётся молча

1. **Двойной запуск при двух окнах.** Естественный код:
   `if task.state == Queued { start().await; task.state = Running; }`.
   Между проверкой и присваиванием — `await`, а значит второе окно успевает
   пройти ту же проверку. Результат: два worktree с одной веткой (второй
   `git worktree add` падает — повезло) или две сессии с одним агентом
   (не падает — не повезло, и человек видит, что агент дважды делает работу).
   Лечится только правилом «переход состояния синхронно, до первого await».
   **Это главная ловушка Модели 3, и она не ловится ни компилятором, ни
   тестом в одном окне.**
2. **Задача-раннер без ключа.** `wit_bindgen::spawn(runner(id))` напрямую:
   останавливать нечем. Кнопка «Stop» умеет только послать Ctrl-C, но раннер
   продолжает слушать `agent-events` мёртвой сессии и держать waitable
   навсегда. За рабочий день — десятки повисших задач; видно только по
   тому, что «Stop» иногда не убирает карточку.
3. **Хвост экрана per-view.** Автор подписывается на `screen-tail` в
   `ViewOpened`. Два окна → две подписки на одну сессию → хост дважды гонит
   те же строки, и кольцо в модели получает дубли. Выглядит как «агент
   печатает всё дважды».
4. **`save_queue()` внутри цикла событий.** Агент печатает 200 строк/с, на
   каждую — сериализация очереди и запись файла. 200 fsync/с. Тихо жрёт
   диск; замечается, когда ноутбук греется.

## 3.5. Что человек увидит

- **Зависший сервер** (агент завис, не отвечает): карточка `waiting 10:34` →
  через 10 мин `Stuck`, уведомление окна, кнопка «Ответить» с полем.
  Остальная очередь продолжает идти — слот занят, но планировщик жив.
- **Отмена**: `Cancelling… (Ctrl-C)` сразу, через 5 с `Cancelled`, worktree
  остался, слот освободился, следующая задача стартовала.
- **Падение плагина**: очередь на диске цела; **агенты живы**, если сессии
  принадлежат демону (см. 3.3) — плагин поднимается, находит их по метке
  `swarm:<id>` и переподписывается за долю секунды, человек видит только
  мигание панели. Если владение оставить `runtime` — агенты умирают вместе с
  плагином, и это будет восприниматься как потеря работы. Этот пункт стоит
  решить до v1.

---

# Задача 4. `runner` — раннер задач с живым выводом и графом зависимостей

## 4.1. Раскладка

Это задача про **пропускную способность**, а не про ожидание. Здесь Модель 3
проверяется на другом: не «умеет ли гость ждать», а «не задохнётся ли всё,
когда в него льют 5000 строк в секунду».

**Арифметика на 5000 строк/с.** 5000 строк × ~80 байт = **400 КБ/с**.

| место | нагрузка | вывод |
|---|---|---|
| чтение `stream<u8>` чанками по 64 КБ | ~7 чтений/с | 7 subtask'ов в секунду — ничто |
| поиск `\n`, разбор SGR | 400 КБ/с линейно, ~0,5–2 мс/с CPU | незаметно |
| кольцевой буфер 2000 строк | вытеснение 5000 раз/с из `VecDeque` | ничто |
| запись лог-файла | 400 КБ/с, буфер 64 КБ → 7 записей/с | ничто |
| **снимок панели** | 2000 строк × 80 байт = **160 КБ на снимок** | **вот это и есть узкое место** |

Если звать `ui.invalidate` на каждую строку — 5000 снимков/с × 160 КБ =
**800 МБ/с сериализации и по WebSocket в каждое окно**. Плагин при этом не
падает и в тестах на коротком выводе работает отлично. Поэтому пейнтер с
дросселем 16 мс здесь не оптимизация, а условие работоспособности: 60
снимков/с × 160 КБ = 9,6 МБ/с, и то много — поэтому снимок отдаёт не весь
буфер, а окно прокрутки (50–80 видимых строк) плюс общее число: **60 × 6 КБ =
360 КБ/с**, приемлемо. `list` в словаре виртуализован — это как раз про это.

**Владение (п. 7 требует, чтобы вывод не дублировался):**

| уровень | содержимое |
|---|---|
| runtime | дерево обнаруженных задач per-проект, `HashMap<RunId, Run>` — процесс, кольцо 2000 строк, ANSI-состояние, лог-файл; граф; история |
| view | какая вкладка активна, «пауза», строка фильтра, позиция прокрутки, избранное отображается, но хранится per-проект на диске |

Буфер один на запуск. Два окна смотрят в один буфер; «пауза» и фильтр —
per-view и применяются при построении снимка. Именно поэтому пауза **не
останавливает чтение** (см. ловушку 3).

**Фоновые задачи:** `Painter` (1), на каждый запуск `Reader(run)` (stdout) и
`ReaderErr(run)` (stderr) — либо один `select` над двумя стримами, что я и
делаю; `GraphDriver(graph_id)` — ведёт топологию; `Watch(task)` — при
включённом переключателе.

**Отмена SIGTERM → 3 с → SIGKILL с дочитыванием.** Тонкость: после `kill`
нельзя сразу закрывать стрим — требуется «вывод дочитывается, статус
честный». Поэтому гаситель не трогает читателя, а только шлёт сигналы;
читатель сам доходит до EOF и ставит статус. Флаг `cancel_requested`
выставляется **до** сигнала, чтобы читатель знал: это `Cancelled`, а не
`Failed`.

**Watch.** `fs-watch` с дебаунсом 300 мс у хоста. «Выключение панели
выключает watch» — значит владелец переключателя — представление: на
`ViewClosed` снимаем все `Watch(*)`, заведённые этим представлением.

## 4.2. Код

```rust
// ============================================ модель запуска

struct Run {
    id: RunId, task: TaskName, cmd: Vec<String>, cwd: PathBuf,
    proc: Option<process::Child>,
    stdin: Option<process::OutputStream>,
    lines: VecDeque<Line>,          // кольцо 2000, ОДНО на запуск
    total_lines: u64,
    sgr: SgrState,                  // состояние парсера между чанками
    log: LogFile,                   // до 5 МБ, потом «…truncated»
    started: u64,
    status: RunStatus,              // Running | Done{code} | Cancelled | Failed{msg}
    cancel_requested: bool,
    graph: Option<GraphId>,
}

// ============================================ 2. живой вывод

async fn start_run(task: TaskName, cwd: PathBuf, graph: Option<GraphId>) -> RunId {
    // env: plugins.runner.env + .env проекта (плагин читает сам)
    let mut env = with(|rt| rt.config.env.clone());
    if let Ok(s) = fs::read_to_string(cwd.join(".env")) { env.extend(parse_dotenv(&s)); }

    let id = with(|rt| rt.next_run_id());
    let spec = process::Spec {
        command: with(|rt| rt.tasks[&task].cmd.clone()), cwd: cwd.clone(), env,
        stdin: Pipe::Piped, stdout: Pipe::Stream, stderr: Pipe::Stream,
        owner: Owner::Runtime,           // переживает закрытие панели
        process_group: true,             // нужно для SIGTERM группе, см. 4.3
    };
    let mut child = match process::spawn(spec).await {
        Ok(c) => c,
        Err(e) => { with(|rt| rt.fail_run(id, e.to_string())); return id; }
    };
    let (out, err) = (child.take_stdout(), child.take_stderr());
    with(|rt| { rt.runs.insert(id, Run::new(id, task, cwd, child, graph)); });

    spawn_tracked(TaskKey::Reader(id), pump(id, out, err));
    id
}

/// Один читатель на два стрима. Держать stdout и stderr двумя задачами
/// проще, но тогда порядок строк между ними теряется сильнее.
async fn pump(id: RunId, mut out: InputStream, mut err: InputStream) {
    let (mut o_open, mut e_open) = (true, true);
    let mut carry_o = Vec::new();
    let mut carry_e = Vec::new();

    while o_open || e_open {
        // Оба чтения — subtask'и компонентной модели; select честный,
        // проигравшая ветка дропается и её subtask отменяется (0.2).
        let ev = if o_open && e_open {
            match future::select(pin!(out.read(64 * 1024)), pin!(err.read(64 * 1024))).await {
                Either::Left((r, _))  => (Stream::Out, r),
                Either::Right((r, _)) => (Stream::Err, r),
            }
        } else if o_open { (Stream::Out, out.read(64 * 1024).await) }
        else            { (Stream::Err, err.read(64 * 1024).await) };

        let (which, chunk) = ev;
        let chunk = match chunk {
            Ok(c) if !c.is_empty() => c,
            _ => { match which { Stream::Out => o_open = false, Stream::Err => e_open = false }; continue }
        };

        // Разбор ВНЕ модели: carry и парсер SGR — локальные переменные.
        let carry = match which { Stream::Out => &mut carry_o, Stream::Err => &mut carry_e };
        carry.extend_from_slice(&chunk);
        let mut batch = Vec::with_capacity(64);
        while let Some(pos) = memchr(b'\n', carry) {
            let raw: Vec<u8> = carry.drain(..=pos).collect();
            batch.push(raw);
        }
        if carry.len() > 1 << 20 { batch.push(carry.split_off(0)); }   // строка-монстр

        // ОДИН заход в модель на чанк, а не на строку: при 5000 строк/с это
        // 7 заходов в секунду вместо 5000.
        with(|rt| {
            let Some(r) = rt.runs.get_mut(&id) else { return };
            for raw in &batch {
                let line = r.sgr.parse_line(raw, which);   // минимальный SGR: 30-37,90-97,1,22,39,0
                r.log.write(raw);                          // до 5 МБ
                if r.lines.len() == 2000 { r.lines.pop_front(); }
                r.lines.push_back(line);
                r.total_lines += 1;
            }
        });
        mark_dirty_run(id);          // грязный флаг; пейнтер решит, когда рисовать
    }

    // EOF обоих стримов: ждём код возврата и ставим ЧЕСТНЫЙ статус
    let code = with(|rt| rt.runs.get_mut(&id).and_then(|r| r.proc.take()))
        .unwrap().wait().await.map(|s| s.code).unwrap_or(-1);
    with(|rt| {
        let r = rt.runs.get_mut(&id).unwrap();
        r.status = if r.cancel_requested { RunStatus::Cancelled }
                   else if code == 0     { RunStatus::Done { code } }
                   else                  { RunStatus::Failed { msg: format!("exit {code}") } };
        rt.history.push_front(HistoryRow { id, task: r.task.clone(), code,
            ms: now() - r.started, log: r.log.path() });
        rt.history.truncate(100);
    });
    prune_old_logs();
    save_history();
    notify_graph(id).await;          // будит драйвер графа
    mark_dirty_run(id);
}

// ============================================ 3. отмена

async fn cancel_run(id: RunId) {
    // Флаг ставим ДО сигнала: читатель, дойдя до EOF, должен знать,
    // что это Cancelled, а не Failed.
    let pid_group = with(|rt| {
        let r = rt.runs.get_mut(&id)?; r.cancel_requested = true;
        r.status = RunStatus::Cancelling; r.proc.as_ref().map(|p| p.group())
    });
    let Some(g) = pid_group else { return };
    mark_dirty_run(id);

    spawn_tracked(TaskKey::Killer(id), async move {
        process::kill_group(g, Signal::Term).await.ok();
        timer::sleep(3_000).await;
        if with(|rt| rt.runs.get(&id).map(|r| r.status.is_active()).unwrap_or(false)) {
            process::kill_group(g, Signal::Kill).await.ok();
        }
        // Читателя НЕ трогаем: он дочитает хвост и сам поставит статус.
    });
}

// ============================================ 3. граф зависимостей

async fn run_graph(root: TaskName, cwd: PathBuf) {
    let gid = with(|rt| rt.new_graph(topo_sort(&root)));      // из justfile
    spawn_tracked(TaskKey::Graph(gid), async move {
        let mut wake = with(|rt| rt.graphs[&gid].wake.subscribe());
        loop {
            // Синхронно: что готово к запуску сейчас (все предки Done{0}).
            let ready: Vec<TaskName> = with(|rt| rt.graphs.get_mut(&gid).map(|g| g.take_ready()).unwrap_or_default());
            if ready.is_empty() && with(|rt| rt.graphs[&gid].is_settled()) { break; }
            for t in ready { start_run(t, cwd.clone(), Some(gid)).await; }
            wake.next().await;                                // будит notify_graph
            // Провал узла: помечаем всю его ветку Skipped, а не Failed —
            // «остановка всей ветки при провале» и честный статус.
            with(|rt| rt.graphs.get_mut(&gid).map(|g| g.propagate_failures()));
            repaint_all();
        }
    });
}

async fn rerun_failed(gid: GraphId) {
    let failed = with(|rt| rt.graphs[&gid].failed_and_skipped());
    with(|rt| rt.graphs.get_mut(&gid).map(|g| g.reset(&failed)));
    with(|rt| rt.graphs[&gid].wake.poke());
}

// ============================================ 4. stdin

async fn send_stdin(id: RunId, text: String) {
    let mut si = with(|rt| rt.runs.get_mut(&id).and_then(|r| r.stdin.take()));
    let Some(mut si) = si else { return };
    // Таймаут обязателен: процесс мог не читать stdin, и запись упрётся
    // в обратное давление навсегда.
    if timeout(2_000, si.write_all(format!("{text}\n").as_bytes())).await.is_none() {
        with(|rt| rt.toast(t!("runner-stdin-blocked")));
    }
    with(|rt| rt.runs.get_mut(&id).map(|r| r.stdin = Some(si)));
}

// ============================================ 5. watch

async fn toggle_watch(view: ViewKey, task: TaskName, on: bool) {
    let key = TaskKey::Watch(view.clone(), task.clone());
    if !on { stop_task(&key); return; }
    let cwd = with(|rt| rt.views[&view].ctx.worktree.path());
    let globs = with(|rt| rt.tasks[&task].watch_globs.clone());
    spawn_tracked(key, async move {
        // дебаунс 300 мс делает ХОСТ — иначе гость просыпается на каждый
        // временный файл сборщика, а их тысячи
        let mut ev = fs_watch::watch(&cwd, &globs, Debounce(300)).await;
        loop {
            if ev.next().await.is_none() { break; }
            // предыдущий запуск гасим, чтобы не плодить параллельные сборки
            if let Some(prev) = with(|rt| rt.last_run_of(&task)) { cancel_run(prev).await; }
            start_run(task.clone(), cwd.clone(), None).await;
        }
    });
}

// ============================================ 2/6/7. снимок

async fn render(view: ViewKey) -> Snapshot {
    with(|rt| {
        let v = &rt.views[&view];
        match v.tab {
            Tab::Tasks => tasks_tree(rt, v),                  // 1: дерево, поиск, избранное
            Tab::Run(id) => {
                let r = &rt.runs[&id];
                let mut root = Stack::new();
                root.push(Row::new()
                    .child(Text::status(&r.status))
                    .child(Button::new("cancel", t!("cancel")))
                    .child(Checkbox::new("pause", t!("pause"), v.paused))
                    .child(Field::new("grep", &v.grep))
                    .child(Button::new("to-terminal", t!("runner-open-in-terminal")))
                    .child(Field::new("stdin", "").placeholder(t!("runner-stdin"))));
                // Пауза морозит ОКНО ПРОКРУТКИ, а не чтение: буфер продолжает
                // наполняться, процесс не встаёт.
                let src: Vec<&Line> = if v.paused { r.lines.range(v.frozen_at..).collect() }
                                      else        { r.lines.iter().collect() };
                let shown = src.iter().filter(|l| v.grep.is_empty() || l.contains(&v.grep));
                // list виртуализован: в снимок уходит окно, а не 2000 строк
                root.push(List::virtual_window(shown, v.scroll, 80)
                          .autoscroll(!v.paused));
                root.push(Text::dim(t!("runner-lines-total", count = r.total_lines)));
                Snapshot::new(root)
            }
            Tab::History => history_table(rt, v),             // 6: таблица, сортировка у хоста
        }
    })
}
```

## 4.3. По требованиям, пункт за пунктом

| № | требование | вердикт | комментарий |
|---|---|---|---|
| 1 | обнаружение justfile/package.json/Makefile/Cargo.toml, дерево, поиск, избранное на диске, горячие клавиши на избранное | **выполнено**, выбор: **статические слоты вместо динамической регистрации** | `commands.register` динамически (помечено в `models.md` как «добавление?») тянет за собой: перестройку палитры команд на лету, конфликт горячих клавиш в момент регистрации, необходимость показывать человеку команды исчезнувшего проекта. Мой вариант: манифест объявляет 9 статических команд `runner.favorite.1…9` с клавишами по умолчанию, а что за ними стоит — настройка `plugins.runner.favorites` (список имён задач per-проект, хранится плагином на диске). Ноль добавлений к протоколу, горячие клавиши переназначаются штатным keymap'ом, и человек видит стабильный список в палитре. **Хуже** тем, что избранных не больше девяти — цена, которую я готов заплатить |
| 2 | живой поток stdout/stderr, 2000 строк, автопрокрутка, пауза, фильтр, ANSI SGR, параллельные задачи со вкладками, переполнение не убивает процесс | **выполнено** | см. арифметику 4.1: без коалесинга перерисовки это 800 МБ/с — работает и убивает; с коалесингом 360 КБ/с. «Переполнение не убивает процесс» обеспечивается тем, что читатель читает всегда, а пауза — свойство снимка |
| 3 | граф с топологией, параллелизм, остановка ветки, «перезапустить упавшие», SIGTERM → 3 с → SIGKILL, дочитывание, статус `cancelled` | **выполнено с добавлением** | нужен **`process.kill-group(signal)` и `Spec.process_group: true`**. `kill(signal)` из списка бьёт по одному pid, а `just test` — это `just` → `sh` → `cargo` → `rustc`; SIGTERM одному `just` оставит внуков жить. *Общее*: любой плагин, который запускает команды проекта, наступит на это |
| 4 | env из настроек и `.env`, ввод в stdin | **выполнено** | `.env` плагин читает сам (preopen проекта на чтение); stdin — `output-stream` с таймаутом на запись |
| 5 | watch по glob, дебаунс 300 мс, выключение панели выключает | **выполнено** | дебаунс у хоста; владелец переключателя — представление |
| 6 | история на диске, 100 записей, таблица с сортировкой, сохранённый вывод до 5 МБ, удаление старых | **выполнено** | `table` с сортировкой у хоста уже в словаре; логи в `logs/<run-id>.log`, обрезка по 5 МБ, удаление при выпадении из 100 |
| 7 | два окна: запуск виден в обоих, вывод не дублируется в памяти, отмена из любого окна | **выполнено** | буфер на запуск, а не на представление; per-view только пауза, фильтр, прокрутка и активная вкладка |

**Новые импорты/узлы:** `process.kill-group` + `process_group` в `Spec`
(*общее*); `fs-watch` с параметром дебаунса (*общее*, уточнение уже
заявленного импорта); `list.virtual_window`/`autoscroll` — это уточнение
существующего виртуализованного `list`, не новый узел.

## 4.4. Где автор ошибётся молча

1. **Перерисовка на строку.** `ui.invalidate` внутри разбора чанка. На
   `cargo build` (200 строк) — идеально. На `cargo test -- --nocapture`
   (5000 строк/с) — 800 МБ/с сериализации, окна встают, и виноватым выглядит
   GPUI. Это ровно тот случай, про который в `CLAUDE.md` написано «измерять
   до диагноза»: симптом «тормозит интерфейс», причина — в плагине.
2. **Пауза как «перестать читать».** Самая естественная реализация паузы —
   не читать стрим. `stream<u8>` с обратным давлением: хост перестаёт читать
   pipe, pipe заполняется (64 КБ), процесс блокируется в `write`. Человек
   нажал «пауза», чтобы прочитать строку, — и сборка встала. Причём «работает»:
   снял паузу, всё поехало. Обнаружится через полгода на длинном тесте с
   таймаутом.
3. **`borrow_mut` кольца через `await`.** `let r = rt.borrow_mut().runs.get_mut(&id); r.push(read().await)`.
   Во втором окне `render` влезает → `BorrowMutError` → трап → все вкладки
   всех окон исчезают. Компилятор это пропускает: `RefCell` на то и `RefCell`.
4. **Читатель, переживший вкладку.** Закрыли вкладку запуска — автор думает,
   что читатель ушёл. Не ушёл (0.1), и не должен: требование 7 говорит, что
   запуск виден в другом окне. Но если автор при закрытии вкладки ещё и
   удалил `Run` из модели, читатель на следующем чанке сделает
   `rt.runs.get_mut(&id)` → `None` → тихо проглотит вывод, и запуск станет
   невидимым зомби, который держит процесс.

## 4.5. Что человек увидит

- **Зависший процесс** (ничего не пишет, не выходит): вывод стоит, статус
  `running 04:12`, счётчик строк не растёт. Панель живая: можно переключить
  вкладку, посмотреть другую задачу, нажать «Cancel». Это работает потому,
  что чтение висит в `await` на async-импорте, а не держит стор.
- **Отмена**: `Cancelling…` мгновенно, хвост вывода дочитывается (обычно
  10–50 мс), затем `cancelled` — не `failed`, код возврата 143 в историю не
  идёт как ошибка.
- **Падение плагина**: все вкладки вывода исчезают во всех окнах, **процессы
  убиты** (владелец `runtime`, стор дропнут), история и логи на диске целы.
  После перезапуска панель показывает историю и строку `3 runs were
  interrupted`. Это неприятно, но честно: раннер без надзирателя — это фоновые
  `cargo build`, о которых никто не знает.

---

# Задача 5. `docker` — панель контейнеров с живыми логами и метриками

## 5.1. Раскладка

Здесь Модель 3 упирается в единственное место, где её ограничения не
обходятся дисциплиной, а требуют решения от хоста: **транспорт**.

### Выбор транспорта: три варианта, цена каждого

| вариант | что даёт | цена | вердикт |
|---|---|---|---|
| **(а) `wasi:sockets`** | TCP есть | **unix domain socket в WASI 0.2 нет** (сказано прямо в `models.md`), а `/var/run/docker.sock` — это UDS. Плюс p2-сокеты **держат стор** (0.8): поток `/events` живёт часами → плагин мёртв часами | **не годится** |
| **(б) `docker` CLI процессом** | ноль добавлений к протоколу; `docker events --format json`, `docker logs -f`, `docker stats --format json` — всё потоковое, всё уже есть через `molf:process` | зависимость от CLI на машине; разный вывод в разных версиях; `docker stats` даёт уже посчитанный CPU% (хорошо) но без сырых счётчиков; на каждый поток — процесс (3 потока = 3 процесса, ~5 МБ RSS каждый); `exec -it` и так через CLI | **рабочий запасной путь** |
| **(в) наш async-импорт с `unix://`** | один транспорт для всего; chunked, keep-alive, TLS — у хоста; поток тела как `stream<u8>` с обратным давлением; таймауты и отмена настоящие (0.2) | новый импорт | **выбираю** |

Конкретно предлагаю **не** новый протокол, а **расширение схемы у уже
запланированного HTTP-импорта**: `molf:http.request` принимает
`unix:///var/run/docker.sock/v1.45/containers/json` (или пару
`{transport: unix(path) | tcp(host,port) | tls(...), request}`). Хост уже
умеет HTTP/1.1 — меняется только то, куда он подключает сокет.

Альтернатива, которую я рассмотрел и отверг: импорт
`molf:net.connect-unix(path) -> (input-stream, output-stream)` и свой
HTTP/1.1-клиент в госте. Дешевле для хоста (30 строк), но переносит в каждый
плагин chunked-кодирование, keep-alive, разбор заголовков и их баги — при
том, что у хоста этот код уже есть и уже протестирован. Плюс сырой UDS — это
право «соединись с любым сокетом», которое невозможно внятно показать
человеку в манифесте, а `unix:///var/run/docker.sock` — можно.

**Оценка общности добавления: общее.** Podman (`podman.sock`), containerd,
Ollama (`--host unix://`), systemd-сокеты, gRPC-демоны, LSP по сокету — всё
это один и тот же UDS+HTTP. Сырых сокетов это не открывает.

**Владение:**

| уровень | содержимое |
|---|---|
| runtime | поколение соединения `Gen`, список контейнеров, кольца логов (5000 строк на контейнер), кольца метрик (300 точек на контейнер), карта `container → rc метрик` |
| view | какие контейнеры выбраны для метрик (**per-view по требованию 7**), активная вкладка логов, поиск, пауза |

**Задачи:**

| задача | сколько | примечание |
|---|---|---|
| `DockerEvents(gen)` | 1 | поток `/events`, живёт часами, backoff при разрыве |
| `DockerLogs(cid)` | 0..N | по одной на **открытую вкладку логов**, не на представление |
| `DockerStats(cid)` | 0..N | по одной на контейнер, **объединяя выбор всех представлений** (rc) |
| `Painter` | 1 | 16 мс |

Ключевой момент требования 7: выбор для метрик — per-view, но **поток —
на контейнер**. Три окна выбрали один и тот же контейнер → один поток
`/stats`, rc=3. Три окна выбрали по два разных → 6 потоков. Наивная
реализация «поток на (view, container)» дала бы 3× трафика и 3× точек.

**Числа.** Окно метрик 5 минут при 1 Гц = **300 точек** × 2 ряда × 4 байта =
2,4 КБ на контейнер. 10 выбранных контейнеров = 24 КБ. Кольцо, не растёт.
Логи: 5000 строк × 80 байт = 400 КБ на контейнер, 10 вкладок = 4 МБ — при
`StoreLimits` 64 МБ это заметно, поэтому вкладок логов не больше 8, дальше
самая старая закрывается.

**Смена `DOCKER_HOST`.** Инкремент `Gen`, затем `stop_task` по **всем**
ключам старого поколения. Одной проверки `gen` после `await` мало: поток
`/events` может висеть в `read()` часами и просто не дойдёт до проверки.
Нужна именно отмена.

## 5.2. Код

```rust
// ============================================ транспорт

fn endpoint() -> Endpoint {
    match with(|rt| rt.config.docker_host.clone()).as_deref() {
        Some(s) if s.starts_with("unix://") => Endpoint::Unix(s[7..].into()),
        Some(s) if s.starts_with("tcp://")  => Endpoint::Tcp(s[6..].parse().unwrap()),
        None => Endpoint::Unix("/var/run/docker.sock".into()),
        Some(other) => Endpoint::Invalid(other.into()),
    }
}

/// Разовый запрос: список, действия.
async fn dk<T: DeserializeOwned>(method: &str, path: &str, body: Option<Json>) -> Result<T, DkErr> {
    let ep = endpoint();
    let r = timeout(10_000, http::request(ep, method, path, docker_headers(), body)).await
        .ok_or(DkErr::Timeout)??;
    if r.status >= 400 { return Err(DkErr::Api(r.status, r.text())); }
    Ok(serde_json::from_slice(&r.body_bytes().await?)?)
}

/// Потоковый запрос: /events, /logs?follow, /stats?stream — тело как stream<u8>.
async fn dk_stream(path: &str) -> Result<http::BodyStream, DkErr> {
    // таймаут ТОЛЬКО на установление соединения, не на тело
    let r = timeout(10_000, http::request_streaming(endpoint(), "GET", path, docker_headers()))
        .await.ok_or(DkErr::Timeout)??;
    if r.status >= 400 { return Err(DkErr::Api(r.status, String::new())); }
    Ok(r.body)
}

// ============================================ 2. поток /events

async fn events_task(gen: Gen) {
    let mut backoff = 0u32;
    loop {
        if with(|rt| rt.gen) != gen { return; }          // нас сменили
        match dk_stream("/v1.45/events?filters={\"type\":[\"container\"]}").await {
            Ok(mut body) => {
                with(|rt| { rt.connected = true; rt.error = None; });
                backoff = 0;
                repaint_all();
                // Ответ живёт часами. Это ровно та операция, на которой
                // p2-крейт убил бы плагин целиком.
                let mut carry = Vec::new();
                loop {
                    let chunk = match body.read(16 * 1024).await {
                        Ok(c) if !c.is_empty() => c,
                        _ => break,                       // разрыв
                    };
                    carry.extend_from_slice(&chunk);
                    while let Some(p) = memchr(b'\n', &carry) {
                        let line: Vec<u8> = carry.drain(..=p).collect();
                        if let Ok(ev) = serde_json::from_slice::<DkEvent>(&line) {
                            with(|rt| rt.apply_event(ev));   // start/stop/die/destroy
                        }
                    }
                    mark_dirty_all();
                }
            }
            Err(e) => with(|rt| { rt.connected = false; rt.error = Some(e.to_string()); }),
        }
        with(|rt| rt.connected = false);
        repaint_all();
        backoff = if backoff == 0 { 1000 } else { (backoff * 2).min(30_000) };
        timer::sleep(backoff).await;
        // После переподключения список мог разъехаться — перечитываем целиком
        if let Ok(list) = dk::<Vec<Container>>("GET", "/v1.45/containers/json?all=1", None).await {
            with(|rt| rt.containers = index(list));
        }
    }
}

// ============================================ 4. логи с мультиплексом

async fn logs_task(cid: ContainerId, gen: Gen) {
    let path = format!("/v1.45/containers/{cid}/logs?follow=1&stdout=1&stderr=1&tail=5000&timestamps=0");
    let mut backoff = 0u32;
    loop {
        if with(|rt| rt.gen) != gen { return; }
        let Ok(mut body) = dk_stream(&path).await else {
            backoff = if backoff == 0 { 1000 } else { (backoff * 2).min(30_000) };
            timer::sleep(backoff).await; continue;
        };
        backoff = 0;
        // Docker multiplexed stream: [stream_type:1][000][size:4 BE][payload]
        let mut carry = Vec::new();
        loop {
            let chunk = match body.read(64 * 1024).await { Ok(c) if !c.is_empty() => c, _ => break };
            carry.extend_from_slice(&chunk);
            let mut batch = Vec::new();
            loop {
                if carry.len() < 8 { break }
                let size = u32::from_be_bytes(carry[4..8].try_into().unwrap()) as usize;
                if carry.len() < 8 + size { break }
                let which = if carry[0] == 2 { Stream::Err } else { Stream::Out };
                let payload: Vec<u8> = carry.drain(..8 + size).skip(8).collect();
                for l in payload.split(|b| *b == b'\n') {
                    if !l.is_empty() { batch.push((which, String::from_utf8_lossy(l).into_owned())); }
                }
            }
            // один заход в модель на чанк
            with(|rt| {
                let ring = rt.logs.entry(cid.clone()).or_default();
                for (w, l) in batch { ring.push_ring(Line::new(w, l), 5000); }
            });
            mark_dirty_all();
        }
    }
}

// ============================================ 5. метрики c rc по представлениям

/// Выбор per-view, поток per-container. Пересчитываем множество нужных
/// контейнеров синхронно и приводим набор задач к нему.
fn reconcile_stats() {
    let want: HashSet<ContainerId> = with(|rt|
        rt.views.values().flat_map(|v| v.metrics.iter().cloned()).collect());
    let have: HashSet<ContainerId> = with(|rt| rt.stats_running.clone());
    for cid in want.difference(&have).cloned().collect::<Vec<_>>() {
        let gen = with(|rt| rt.gen);
        with(|rt| { rt.stats_running.insert(cid.clone()); });
        spawn_tracked(TaskKey::DockerStats(cid.clone()), stats_task(cid, gen));
    }
    for cid in have.difference(&want).cloned().collect::<Vec<_>>() {
        with(|rt| { rt.stats_running.remove(&cid); rt.metrics.remove(&cid); });
        stop_task(&TaskKey::DockerStats(cid));
    }
}

async fn stats_task(cid: ContainerId, gen: Gen) {
    let Ok(mut body) = dk_stream(&format!("/v1.45/containers/{cid}/stats?stream=1")).await else { return };
    let mut prev: Option<CpuSample> = None;
    let mut carry = Vec::new();
    loop {
        if with(|rt| rt.gen) != gen { return; }
        let chunk = match body.read(16 * 1024).await { Ok(c) if !c.is_empty() => c, _ => break };
        carry.extend_from_slice(&chunk);
        while let Some(p) = memchr(b'\n', &carry) {
            let line: Vec<u8> = carry.drain(..=p).collect();
            let Ok(s) = serde_json::from_slice::<DkStats>(&line) else { continue };
            let cpu = prev.map(|p| s.cpu_percent(&p)).unwrap_or(0.0);
            prev = Some(s.cpu_sample());
            with(|rt| {
                let m = rt.metrics.entry(cid.clone()).or_default();
                m.cpu.push_ring(cpu, 300);                    // 5 минут при 1 Гц
                m.mem.push_ring(s.memory_usage_mb(), 300);
            });
        }
        mark_dirty_all();
    }
}

// ============================================ 3/6. действия и compose

async fn on_action(view: ViewKey, id: &str, row: Option<RowId>) {
    let cid = row.map(|r| ContainerId::from(r));
    match id {
        "start"   => { dk::<Empty>("POST", &format!("/v1.45/containers/{}/start", cid.unwrap()), None).await.ok(); }
        "stop"    => { dk::<Empty>("POST", &format!("/v1.45/containers/{}/stop?t=10", cid.unwrap()), None).await.ok(); }
        "restart" => { dk::<Empty>("POST", &format!("/v1.45/containers/{}/restart", cid.unwrap()), None).await.ok(); }
        "remove"  => {                                    // двухшаговое подтверждение
            let c = cid.unwrap();
            if with(|rt| rt.views[&view].confirm.as_ref() != Some(&c)) {
                with(|rt| rt.views.get_mut(&view).unwrap().confirm = Some(c)); mark_dirty(view); return;
            }
            dk::<Empty>("DELETE", &format!("/v1.45/containers/{c}?force=1"), None).await.ok();
            with(|rt| rt.views.get_mut(&view).unwrap().confirm = None);
        }
        "exec" => {
            // НЕ пытаемся сделать интерактивный терминал в панели:
            // у molf для этого есть сессии.
            let c = cid.unwrap();
            let cwd = with(|rt| rt.views[&view].ctx.cwd.clone());
            if let Ok(sid) = sessions::create(&cwd, &["docker","exec","-it",&c,"sh"], &format!("docker:{c}")).await {
                window::reveal(Target::Session { view: view.clone(), session: sid }).await.ok();
            }
        }
        "compose-up"   => compose(view, &["up", "-d"]).await,
        "compose-down" => compose(view, &["down"]).await,
        "compose-logs" => compose_logs(view).await,       // живой вывод, как в задаче 4
        _ => {}
    }
}

async fn compose(view: ViewKey, args: &[&str]) {
    let dir = match find_compose(&with(|rt| rt.views[&view].ctx.project.clone())) {
        Some(d) => d, None => { with(|rt| rt.toast(t!("docker-no-compose"))); return }
    };
    // Процессом: compose — это отдельный бинарь/плагин docker'а, не Engine API
    let mut env = vec![];
    if let Some(h) = with(|rt| rt.config.docker_host.clone()) { env.push(("DOCKER_HOST".into(), h)); }
    match timeout(120_000, process::run_in("docker", &[&["compose"], args].concat(), &dir, env)).await {
        Some(Ok(o)) if o.ok() => with(|rt| rt.toast(t!("docker-compose-ok"))),
        Some(Ok(o))           => with(|rt| rt.toast(o.stderr)),
        Some(Err(e))          => with(|rt| rt.toast(e.to_string())),
        None                  => with(|rt| rt.toast(t!("docker-compose-timeout"))),
    }
}

// ============================================ 7. три окна, смена DOCKER_HOST

async fn on_event(ev: Event) {
    match ev {
        Event::ViewOpened { key, ctx } => {
            let first = with(|rt| { rt.views.insert(key, ViewState::restore_or_new(&key, &ctx)); rt.views.len() == 1 });
            if first { let g = with(|rt| rt.gen); spawn_tracked(TaskKey::DockerEvents(g), events_task(g)); }
            refresh_list().await;
        }
        Event::ViewClosed { key } => {
            let last = with(|rt| { rt.views.remove(&key); rt.views.is_empty() });
            reconcile_stats();                       // выбор этого окна снят → лишние потоки гаснут
            if last {
                // «закрытие последней панели гасит все потоки»
                let g = with(|rt| rt.gen);
                stop_task(&TaskKey::DockerEvents(g));
                for cid in with(|rt| rt.logs_open.drain().collect::<Vec<_>>()) { stop_task(&TaskKey::DockerLogs(cid)); }
                for cid in with(|rt| rt.stats_running.drain().collect::<Vec<_>>()) { stop_task(&TaskKey::DockerStats(cid)); }
            }
        }
        Event::Action { view, id: ref a, .. } if a == "toggle-metric" => {
            with(|rt| rt.views.get_mut(&view).unwrap().toggle_metric(/* row */));
            reconcile_stats();                       // per-view выбор, per-container поток
        }
        Event::ConfigChanged { .. } => {
            let old = with(|rt| rt.config.docker_host.clone());
            let new = config::get_string("plugins.docker.docker-host").await;
            if new != old {
                // Смена поколения: проверки gen после await НЕДОСТАТОЧНО —
                // /events висит в read() часами и до проверки не дойдёт.
                // Нужна именно отмена по ключам.
                let old_gen = with(|rt| { rt.gen.0 += 1; rt.config.docker_host = new; Gen(rt.gen.0 - 1) });
                stop_task(&TaskKey::DockerEvents(old_gen));
                for cid in with(|rt| rt.logs_open.iter().cloned().collect::<Vec<_>>()) {
                    stop_task(&TaskKey::DockerLogs(cid.clone()));
                }
                for cid in with(|rt| rt.stats_running.iter().cloned().collect::<Vec<_>>()) {
                    stop_task(&TaskKey::DockerStats(cid.clone()));
                }
                with(|rt| { rt.containers.clear(); rt.logs.clear(); rt.metrics.clear(); });
                let g = with(|rt| rt.gen);
                spawn_tracked(TaskKey::DockerEvents(g), events_task(g));
                reconcile_stats();
                refresh_list().await;
            }
        }
        _ => {}
    }
}
```

## 5.3. По требованиям, пункт за пунктом

| № | требование | вердикт | комментарий |
|---|---|---|---|
| 1 | Engine API по unix-сокету, `DOCKER_HOST`, контексты | **невыполнимо без добавления; с добавлением выполнено** | UDS в WASI 0.2 нет, `wasi:sockets` дал бы только TCP и всё равно держал бы стор. Добавление: **схема `unix://` у нашего HTTP-импорта** (*общее*: podman, ollama, containerd, LSP по сокету). Запасной путь без добавлений — `docker` CLI, цена в таблице 5.1. Docker-контексты читаю сам из `~/.docker/contexts/meta/*/meta.json` — для этого нужен preopen домашнего каталога docker'а, объявленный в манифесте на чтение (*частное*) |
| 2 | `/events`, без опроса, переподключение с backoff | **выполнено** | часами живущий поток в фоне — это то, ради чего Модель 3 и берут. Через p2-крейт это был бы «плагин мёртв часами» |
| 3 | start/stop/restart/remove с подтверждением, `exec -it` сессией, «показать сессию» | **выполнено** | подтверждение двухшаговое (модалок в словаре нет); `exec -it` осознанно через сессию molf, а не через hijacked-соединение Engine API: у molf уже есть терминал, PTY и изменение размера, дублировать их в панели бессмысленно |
| 4 | потоковые логи, мультиплекс с 8-байтовым заголовком, вкладка на контейнер, 5000 строк, поиск, пауза, «с начала» | **выполнено** | разбор заголовка тривиален; «с начала» — переоткрытие потока с `tail=all`, но с потолком 5000 в кольце |
| 5 | `/stats?stream=1` раз в секунду для выбранных, CPU% и память графиком, окно 5 минут, данные не растут | **выполнено с добавлением узла** | **графика в словаре нет.** Предлагаю узел `sparkline { values: list<f32>, min, max, role, height }` — *общее*: метрики здесь, скорость закачки в задаче 1, расход rate-limit в задаче 2, длительность запусков в задаче 4. Цена: один вариант в перечислении узлов снимка + ~150 строк рисования в GPUI, без интерактивности (ни hover, ни зума — иначе это уже отдельная подсистема). **Деградация без добавления**: `mono`-строка блочными символами `▁▂▃▄▅▆▇█` — ноль цены, читается, но это не график, а его имитация, и при 300 точках в 80 колонок придётся усреднять. Я бы взял `sparkline` |
| 6 | compose: найти файл, `up -d`, `down`, `logs` с живым выводом | **выполнено** | процессом; живой вывод — ровно механизм задачи 4 |
| 7 | три окна показывают одно и то же, выбор метрик per-view, закрытие последней панели гасит потоки, смена `DOCKER_HOST` переподключает всё | **выполнено** | `reconcile_stats` разводит «выбор per-view» и «поток per-container»; смена хоста — через поколение **и явную отмену по ключам**, потому что одной проверки `gen` после `await` для часами висящего чтения недостаточно |

**Новые импорты/узлы:** схема `unix://` у HTTP-импорта (*общее*), узел
`sparkline` (*общее*), preopen каталога docker-контекстов (*частное*).

## 5.4. Где автор ошибётся молча

1. **Привычная HTTP-библиотека.** Автор берёт `waki` или `wstd` — они есть
   во всех примерах, они p2, они работают. И первый же `/events` уходит в
   синхронный импорт, **держащий стор часами** (0.8). Плагин перестаёт
   отвечать вообще: ни `render`, ни `on_event`, ни другие задачи. И это не
   выглядит как ошибка автора — это выглядит как «molf подвис». **Самая
   дорогая ловушка Модели 3 из всех пяти задач**, потому что она встречает
   автора на первой строчке и молчит до первого долгого запроса.
2. **Поток `/events` без cancel-token.** Сменили `DOCKER_HOST` — новый поток
   поднялся, старый висит в `read()` и не проверит `gen` никогда (событий с
   мёртвого сокета не будет, но и разрыва может не быть — сокет живой,
   просто не тот). Хендла нет (0.1), снять нечем. Утечка на весь срок жизни
   плагина; внешне — «иногда показываются контейнеры со старого хоста».
3. **Поток метрик на (view, container).** Три окна выбрали `postgres` → три
   `/stats?stream=1` → три раза по 1 Гц JSON, три кольца, три раза память.
   Работает. При 10 контейнерах и трёх окнах — 30 потоков и 30 задач вместо
   10. Обнаруживается по нагрузке на dockerd.
4. **Кольцо метрик без потолка.** `Vec::push` вместо `push_ring`: 1 Гц × 10
   контейнеров × сутки = 864 000 точек × 8 байт = 7 МБ. Не падает, но при
   `StoreLimits` 64 МБ и нескольких таких плагинах — падает через неделю
   аптайма, и виновник неочевиден.

## 5.5. Что человек увидит

- **Зависший сервер** (dockerd принял соединение и молчит): разовые запросы
  падают через 10 с с `docker: request timed out`, список становится серым с
  пометкой `not responding`, кнопка `Reconnect`. Потоки логов и метрик
  замирают, но не рвутся — если dockerd оживёт, они продолжатся сами.
  Панель всё это время живая.
- **Отмена** (закрыли вкладку логов): поток гаснет за один цикл, у dockerd
  освобождается соединение; `stopped following logs`.
- **Падение плагина**: панель исчезает во всех трёх окнах,
  **контейнеры не тронуты** — они не наши процессы, мы их только наблюдали.
  Открытые `docker exec` сессии остаются жить: они принадлежат демону, а не
  плагину. После перезапуска панель переподключается и показывает всё
  заново; логи и метрики начинаются с нуля (они были в памяти).

---

# Итог: оценка Модели 3 на пяти задачах

## Сводная таблица

| | 1 `lsp-diag` | 2 `gh-prs` | 3 `swarm` | 4 `runner` | 5 `docker` |
|---|---|---|---|---|---|
| требований выполнено | 6 из 7 | 6 из 7 | 5 из 7 | 6 из 7 | 6 из 7 |
| с оговоркой | процесс не переживает перезапуск плагина | `GH_HOST` требует allowlist из настроек | сессии не переживают перезапуск демона; владелец сессии надо менять | `kill-group` надо добавить | нет графика; `exec` через сессию, а не через API |
| невыполнимо | — | — | — | — | UDS без добавления |
| добавлений | 2 | 2 | 2 | 2 | 3 |

Ни одна из пяти задач не упёрлась в **способ ожидания**. Все оговорки — про
права, владение и словарь UI, то есть про контракт хоста, а не про Модель 3.
Это сильный результат: как механизм «как гость ждёт», Модель 3 закрывает все
пять задач.

## Что легко — и заметно легче, чем в других моделях

1. **Долгоживущие фоновые задачи.** `spawn` под `init()` — и плагин живёт
   между вызовами буквально, без «рабочих инстанций», без обмена сообщениями
   через хост, с общей памятью и общим состоянием. Очередь `swarm` крутится
   при закрытых панелях; поток `/events` живёт часами; читатель stdout
   `rust-analyzer` — просто цикл. Это ровно то, чего хотел владелец
   («плагин не мёртв между вызовами»), и здесь оно получается без единой
   хитрости.
2. **Несколько окон.** Реентерабельность означает, что `render` третьего окна
   не ждёт, пока `on_event` первого закончит сетевой запрос. Ни очереди, ни
   дедлайнов, ни «второе представление не обслуживается».
3. **Ожидание нескольких вещей сразу.** `select` над двумя стримами —
   обычный `futures::select`, который в Моделях 1 и 2 пришлось бы городить
   вручную поверх pollable.
4. **Отмена операции изнутри гостя.** Дроп future импорта = `subtask.cancel`
   = хост абортит свою задачу (0.2). Это настоящая отмена, а не «перестал
   смотреть». На ней держатся таймауты во всех пяти плагинах.
5. **Потоки как первоклассная сущность.** `stream<u8>` с обратным давлением
   решает и логи docker'а, и stdout раннера, и прогресс закачки — одним
   механизмом, без «забери stdout до 1 МиБ».

## Что через боль

1. **Каждая пара «проверил — сделал» стала гонкой.** Реентерабельность
   работает не только когда удобно: два окна нажали «Start» — два `on_event`
   действительно идут одновременно. Дисциплина («переход состояния до первого
   await») лечит это полностью, но её не проверяет ни компилятор, ни тест в
   одном окне. Это налог на каждый обработчик во всех пяти плагинах.
2. **Остановка фоновой задачи.** Хендла нет, и обходной путь —
   `wit_stream::new::<u8>()` как cancel-token — нигде не описан как приём;
   до него надо додуматься самому или прочитать `unit_stream.rs`. Без
   `spawn_tracked` все пять плагинов текут задачами, и течь видно только
   косвенно.
3. **Межзадачная коммуникация.** `futures::channel::oneshot`/`mpsc` между
   задачами — **паника в рантайме** (0.6), то есть смерть плагина. Автор,
   пишущий на Rust, потянется к ним первым делом.
4. **Коалесинг перерисовок.** Ни в одной из пяти задач нельзя звать
   `invalidate` из цикла чтения. В задаче 4 разница — 800 МБ/с против
   360 КБ/с. Это надо знать заранее; узнаётся постфактум по «тормозит GPUI».
5. **Разведение «per-view» и «per-resource».** Выбор метрик per-view, поток
   per-container; фильтр per-view, диагностики per-worktree; вкладка
   per-view, буфер per-run. Правильно почти всегда одинаково, но каждый раз
   это отдельное решение автора.

## Что невозможно (в wasmtime 48, сегодня)

1. **Хост не может остановить одну задачу гостя.** `func.rs:51‑58`:
   hard-cancel только дропом всего стора. Зациклившаяся или залипшая задача
   не снимается — снимается весь плагин со всеми окнами, процессами и
   очередями.
2. **Хост не может поставить таймаут на вызов гостя.** `concurrent.rs:1117‑1150`,
   #11869/#11870: «не получится надёжно сделать select внутри `run_concurrent`»,
   рекомендация — таймаут на весь `run_concurrent`, то есть на весь плагин.
3. Следствие 1+2: **надзор в Модели 3 бинарный.** Либо плагин жив целиком,
   либо убит целиком. Нет «прервали зависший вызов, остальное работает» —
   а это то, что Модель 1 даёт из коробки (дроп future = смерть одной
   инстанции) и Модель 2 даёт сторожем по «времени невозврата в poll».
4. **«Принеси свою либу» несовместимо с конкурентностью.** Вся экосистема
   крейтов — p2; p2-импорт держит стор. Значит правило «никаких привычных
   крейтов» — не стилистическое предпочтение, а условие работоспособности.
   А это прямо противоречит желанию владельца «дать импортировать всякие
   либы для запросов». В Модели 3 их можно импортировать — и они будут
   работать — но каждая такая либа выключает конкурентность и с ней всё,
   ради чего Модель 3 выбрана. Причём **выключает молча**.

## Сколько понятий держать в голове

Полный список того, что автор плагина обязан знать, чтобы не написать
молча-сломанный плагин под Моделью 3:

1. Экспорт реентерабелен: `render` может войти между двумя `await` в `on_event`.
2. Поэтому `borrow_mut` не живёт через `await`; состояние — только через
   синхронное замыкание.
3. Поэтому переход состояния, защищающий от дублей, делается до первого `await`.
4. `spawn` не даёт хендла; задача переживает возврат экспорта и живёт до
   смерти инстанции.
5. Остановить её можно только своим cancel-token'ом на `stream`/`future`
   компонентной модели.
6. Rust-каналы между задачами — паника (`inter-task-wakeup`).
7. Дроп future импорта = настоящая отмена subtask'а; на этом строятся таймауты.
8. Любой p2-крейт держит стор и выключает всё вышеперечисленное.
9. Перерисовку надо коалесить; из цикла чтения `invalidate` не зовут.
10. Поколения: после каждого `await` проверить, что настройки/соединение не
    сменились, — и что проверки мало, если задача висит в долгом чтении.
11. `backpressure_inc/dec` — если нужно окно эксклюзивности.
12. Владение: runtime / view / ресурс — и что переживает reconnect, перезапуск
    плагина, перезапуск демона (три разных ответа).

**Двенадцать.** Для сравнения, у Модели 2 из этого списка отпадают пункты
1–3 и 11 (реентерабельности нет по построению), а 5–6 заменяются обычным
`cx.spawn` с хендлом. У Модели 1 отпадают 1–3, 5–8, 11, но добавляются
рабочие инстанции и обмен сообщениями. То есть **Модель 3 — самая
требовательная к автору из трёх**, и требовательна она в тех местах, где
ошибка не даёт диагностики.

## Готова ли к v1 — честно

**Нет, не как единственная модель.** Три причины, по убыванию веса:

1. **Надзор бинарный, а надзор — это то, ради чего плагины вообще в
   песочнице.** Спека уже требует «зависший плагин не роняет окно», «три
   падения — выключен», «эпохи прерывают вход дольше 1 с». В Модели 3
   «прервать вход» физически нечем: вход не прерывается, задача не
   снимается, таймаут на вызов ненадёжен. Единственный рычаг — убить стор,
   то есть у человека в трёх окнах одновременно исчезает панель, гибнут
   LSP-серверы, запущенные сборки и агенты. Это допустимо как редкая
   аварийная мера и недопустимо как штатная реакция на «один запрос завис».
2. **Незрелость названа самим wasmtime.** «support is very incomplete»,
   #11869/#11870 открыты, `wit-bindgen` 0.62 сломан и версии приходится
   пришпиливать, `spawn` сам в докблоке пишет «if possible it's recommended
   to avoid this». Мы бы строили обязательства перед авторами плагинов —
   формат WIT, семантику отмены, гарантии жизни задач — на API, который
   авторы называют черновиком. Это то, что в `CLAUDE.md` названо решением,
   чьи посылки надо перепроверять: здесь они заведомо сдвинутся.
3. **Конфликт с тем, чего хочет владелец.** «Дать импортировать всякие либы»
   и Модель 3 в 2026 году несовместимы: либы p2, p2 держит стор. Мы бы дали
   гибкость и тут же её отобрали, причём молча.

**Что Модель 3 доказала на этих пяти задачах**, и это ценно независимо от
вердикта: *правильная целевая картина именно такая*. Плагин с собственной
жизнью, фоновыми задачами, честным `async`, потоками с обратным давлением и
реентерабельным интерфейсом — это то, что закрывает все пять задач без
натяжек. Вопрос только в том, чем эту картину реализовать **сегодня**.

**Моя рекомендация как автора плагинов:** взять Модель 3 как *цель* и
Модель 2 как *реализацию v1*. Модель 2 даёт ту же картину для автора (своя
жизнь, фоновые задачи, ожидание где угодно), даёт работающие p2-крейты, даёт
хендлы на задачи и кооперативную отмену — и при этом оставляет хосту
работающий рычаг надзора («сколько гость не возвращался в poll»). Цена — нет
реентерабельности, но из пяти задач ни одна её не потребовала: везде, где я
её использовал, она была удобством, а не необходимостью. Когда #11833 и
#11869/#11870 закроются и экосистема переедет на p3, переход Модель 2 →
Модель 3 для автора плагина — это смена SDK, а не переписывание плагина:
`cx.spawn` становится `wit_bindgen::spawn`, `block_on` уходит, остальное то же.

И отдельно, поперёк всех моделей: **пункт 0.3 надо перепроверить спайком до
любого решения.** Если в `models.md` записано «отмена: дроп future вызова
хостом» как свойство Модели 3, а wasmtime прямым текстом говорит обратное —
то любое сравнение моделей по надзору сейчас опирается на неверную посылку.
