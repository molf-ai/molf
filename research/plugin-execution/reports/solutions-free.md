# Две архитектуры плагинов, которых нет в `models.md`

Короткий ответ на главный вопрос: **да, есть вариант заметно проще всех трёх
моделей, и он не жертвует надзором.** Три модели различаются тем, *как гость
ждёт*, но у всех трёх одна общая предпосылка, которую никто не взвешивал:
**хост зовёт в гостя**. Из неё растёт почти вся сложность — нереентерабельность,
владельцы эффектов, дедлайны на вызов, рабочие инстанции, «вызов» и «операция»
как отдельные сущности, четыре срока жизни. Если перевернуть эту предпосылку —
хост не зовёт, а **кладёт письмо в ящик**, — половина механики просто исчезает,
а гость получает право ждать сколько угодно, потому что ждёт он **свой
собственный поток и ничей больше**.

Ниже два варианта:

- **A. «Программа и почта»** — плагин это обычная программа с `fn main()`,
  живущая, пока жив плагин; хост никогда в неё не заходит, а общается одним
  почтовым ящиком. Рекомендую.
- **B. «Трубы и редьюсер»** — плагин это одна чистая функция
  `update(событие) -> команды`; всё долгоживущее держит хост, плагин не ждёт
  никогда, потому что ждать ему нечем. Проще всего из всего, что я видел, но
  платит выразительностью — и именно теми вещами, которые владелец назвал
  вслух.

Я собрал спайк на wasmtime 48.0.1, чтобы не рассуждать про рантайм на словах:
`scratchpad/free-spike/` (`measurements.txt`). Все числа ниже с пометкой
«**замерено**» — оттуда; остальное помечено «**не проверял**».

---

## 0. Диагноз: откуда в трёх моделях сложность

Разберём, почему сегодняшняя модель вынуждена быть сложной. Цепочка такая:

1. Хост зовёт экспорт гостя (`handle`, `render`).
2. Инстанция wasmtime нереентерабельна: пока идёт один вызов, второй нельзя.
3. Значит, вызов обязан быть коротким, иначе второе окно того же плагина не
   обслуживается (замерено в `research/plugin-api`: блокирующий импорт 100 мс
   держит экспорт 102 мс).
4. Значит, ни один импорт не должен ждать (PL3).
5. Значит, у долгой работы нет естественного места в коде автора — её надо
   разрезать на «запустил» и «пришло событие».
6. Значит, нужен способ связать половинки: `operation-id`.
7. Значит, нужен владелец операции, иначе непонятно, когда её убирать (PL25).
8. Значит, нужны «вызов» и «поколение» как отдельные сущности (PL22).
9. Значит, нужны журнал эффектов, `settled`, атомарность отмены, дедупликация.
10. Значит, нужен `LocalPool` в SDK и правило «`block_on` запрещён» (PL16, D38).

Десять понятий, и все они — следствия пункта 1. Модель 2 обрывает цепочку на
шаге 2 (хост зовёт один раз и больше не заходит), модель 3 — на шаге 2 другим
способом (wasmtime сам мультиплексирует вызовы), но **обе оставляют шаг 1 в
силе** и вместе с ним — набор из десятка WIT-интерфейсов-возможностей с
ресурсами, хендлами и владельцами.

Правило проекта — «прежде чем опираться на прошлый вывод, перепроверь его
посылки». Посылка замера, из которого выросли PL3 и D38, — «хост зовёт
экспорты в одну инстанцию, и вызовов может быть несколько». **Убери эту
посылку, и вывод «импорт не должен ждать» становится беспочвенным**: если в
инстанцию не заходит никто, кроме неё самой, блокирование внутри неё не мешает
ничему, кроме неё самой. Это и есть содержание архитектуры A.

Взгляд наружу подтверждает: **все плагинные системы с богатым интерфейсом,
которые реально работают, дают плагину живой процесс со своим циклом** —
VS Code (отдельный extension host на Node), Obsidian (полноценный JS-рантайм и
своё состояние), Raycast (React-приложение плагина со своим жизненным циклом),
Erlang/OTP и Lunatic (процесс с почтовым ящиком и супервизором). Обратный
выбор — «плагин мёртв между вызовами» — делают Cloudflare Workers и Deno
Deploy, и делают его **по причине, которой у нас нет**: у них миллионы
арендаторов на машину и надо уметь не держать ничего. У нас один человек и
десяток плагинов; платить за чужой масштаб нечем и незачем.

---

# A. «Программа и почта»

## A.1. Суть в десяти строках

1. Плагин — обычная программа: `fn main()`, которая работает, пока плагин
   включён. Между «вызовами» он не умирает: он просто ждёт следующего письма.
2. Сверх обычного WASI хост даёт ровно **один** импорт — почтовый ящик:
   `recv()` (ждёт следующее событие) и `send(запрос)`.
3. **Всё** остальное — сессии, процессы, HTTP, наблюдение за файлами, таймеры,
   настройки, секреты, уведомления, интерфейс — это варианты одного типа
   `request` и одного типа `event`. Ни одного дополнительного интерфейса.
4. Хост **никогда не заходит в гостя**. Он кладёт письмо в ящик; гость сам
   решает, когда его прочитать. Реентерабельности не существует как проблемы.
5. Ждать разрешено и естественно: `recv()` блокирует поток плагина, а поток
   у плагина свой. `block_on` не нужен — нечего и не над чем.
6. Ждать одновременно несколько вещей не нужно: хост мультиплексирует всё в
   один ящик. Автор никогда не пишет `select`, `poll` и `async`.
7. Долгую работу можно делать тремя способами, на выбор автора: попросить
   хост (и получать письма о ходе), сделать самому (`wasi:http`, свой крейт,
   чтение файла), или отдать **актору** — второй инстанции того же `.wasm`
   со своим ящиком и своим потоком.
8. Интерфейс — по-прежнему снимок данными, но снимок **толкает гость**
   (`send(publish(view, snapshot))`), а не тянет хост вызовом `render`.
9. Надзор целиком снаружи: непрочитанная почта, эпоха на счётные петли,
   убийство — трап из блокирующего импорта. Ресурсы принадлежат инстанции и
   умирают вместе с ней. Одно правило уборки вместо владельцев и поколений.
10. `println!` из плагина уходит в журнал плагина, который видно человеку.

## A.2. Контракт целиком

Весь WIT-мир — вот столько:

```wit
package molf:plugin@0.1.0;

interface mailbox {
    // Единственное место в жизни плагина, где он ждёт.
    recv: func() -> result<event, closed>;
    // Ничего не ждёт и ничего не возвращает, кроме номера для связи ответа.
    send: func(req: request) -> u64;
}

variant request {
    publish(view-snapshot), status(status-item), notify(notice), reveal(reveal),
    spawn(spawn-req), write-stdin(stdin-chunk), signal(signal-req),
    http(http-req), download(download-req), watch(watch-req), timer(timer-req),
    session-create(session-req), session-send(send-req), session-tail(tail-req),
    session-list(list-req), secret-get(string), secret-set(secret),
    command-register(command), actor-spawn(actor-req), actor-send(actor-msg),
    cancel(u64),
}

variant event {
    started(started), shutdown,
    view-opened(view-ctx), view-closed(view-id), view-context(view-ctx),
    view-surfaces(surfaces), action(action), field-changed(field), command(command-ev),
    config(config-change),
    reply(reply),            // ответ на запрос с тем же номером
    frames(frames),          // пачка готовых кадров из потока
    progress(progress), exited(exited), failed(failed),
    agent(agent-ev), timer-fired(u64), actor-message(actor-msg),
}

world plugin {
    import mailbox;
    // экспортов нет: точка входа — wasi:cli/run, то есть обычный main
}
```

Один интерфейс, две функции, два варианта. Сравни с сегодняшним миром: семь
интерфейсов (`process`, `http`, `sessions`, `window`, `control`, `config`,
`ui`, `events`) плюс два экспорта плюс модель владельцев.

**Типизация сохраняется полностью.** Это по-прежнему WIT и Canonical ABI, а не
самодельный кодек: `request` и `event` — обычные варианты, опечатка в поле —
ошибка компиляции, раскладку делает Canonical ABI. D30 не нарушается.

Что видит автор в SDK — пять глаголов:

```rust
let m = molf::connect();     // ящик
m.recv()                     // следующее событие (ждёт)
m.send(req)                  // отправить, ответ придёт письмом
m.call(req)                  // отправить и дождаться ответа (сахар поверх recv)
m.publish(view, ui)          // снимок интерфейса
```

`call` — единственная хитрость SDK: он шлёт запрос и крутит `recv`, складывая
непричастные письма во внутреннюю очередь, пока не придёт ответ с нужным
номером; цикл потом разбирает очередь. Это классический синхронный вызов
поверх асинхронного канала, и он честно стоит того, что стоит: **пока автор в
`call`, его панель не реагирует.** У `call` поэтому есть дедлайн, по умолчанию
короткий; для долгого нужно написать это явно.

## A.3. Что видит автор: задача 1 (`lsp-diag`)

```rust
// Весь плагин — одна программа и один цикл. Никакого async, никакого poll.
use molf::{ui, Event, Framing, Id, Req, Unpack, ViewId};
use std::collections::HashMap;

struct Server {
    proc: Id,                              // процесс у хоста
    watch: Id,                             // наблюдатель каталога
    diags: HashMap<String, Vec<Diag>>,     // файл -> диагностики
    views: Vec<ViewId>,                    // какие представления на нём сидят
    linger: Option<Id>,                    // таймер гашения после последнего окна
    fails: u32,
    error: Option<String>,
}

struct App {
    m: molf::Mailbox,
    exe: Option<String>,                   // путь к серверу: настройка или скачанный
    srv: HashMap<String, Server>,          // worktree -> сервер. Один на worktree.
    of_view: HashMap<ViewId, String>,      // представление -> worktree
    level: HashMap<ViewId, Level>,         // фильтр у каждого окна свой
    dl: Option<(Id, u64, u64)>,            // скачивание: id, готово, всего
}

fn main() {
    let m = molf::connect();
    let mut app = App::new(m);
    println!("lsp-diag started");          // -> журнал плагина, видно человеку
    loop {
        let Ok(ev) = app.m.recv() else { return };   // единственное ожидание
        app.handle(ev);
        app.repaint();                     // публикует только изменившееся
    }
}

impl App {
    fn handle(&mut self, ev: Event) {
        match ev {
            // Перезапуск демона или плагина: бинарник уже лежит в папке данных.
            Event::Started { .. } => {
                self.exe = self.cfg_path().or_else(|| self.installed_path());
            }
            Event::ViewOpened { view, ctx, .. } => {
                let wt = ctx.worktree.clone();
                self.of_view.insert(view, wt.clone());
                self.ensure_server(&wt);                  // два окна на одном
                let s = self.srv.get_mut(&wt).unwrap();   // worktree делят сервер
                s.views.push(view);
                if let Some(t) = s.linger.take() { self.m.send(Req::Cancel(t)); }
            }
            Event::ViewClosed { view } => {
                let Some(wt) = self.of_view.remove(&view) else { return };
                let s = self.srv.get_mut(&wt).unwrap();
                s.views.retain(|v| *v != view);
                if s.views.is_empty() {
                    // Не гасим сразу: минута на то, чтобы окно вернулось.
                    s.linger = Some(self.m.send(Req::Timer { ms: 60_000, key: wt }));
                }
            }
            Event::TimerFired { key } => {
                if let Some(s) = self.srv.get(&key) {
                    if s.views.is_empty() { self.kill_server(&key); }
                }
            }
            // Хост режет stdout сервера по Content-Length и шлёт готовые кадры.
            // Поэтому автору не нужен ни буфер, ни разбор обрамления.
            Event::Frames { id, frames } => {
                for f in frames { self.on_lsp(id, serde_json::from_slice(&f).unwrap()); }
            }
            Event::Exited { id, code } => self.restart_with_backoff(id, code),
            Event::Changed { id, paths } => self.did_change(id, paths),
            Event::Progress { id, done, total } => self.dl = Some((id, done, total)),
            Event::Reply { id, body } if self.dl_is(id) => {
                self.exe = Some(body.path());               // скачали и проверили
                self.dl = None;
                self.restart_all();
            }
            Event::Config { .. } => { self.exe = self.cfg_path().or(self.exe.take());
                                      self.restart_all(); }
            Event::Action { view, id, fields } => match id.as_str() {
                "install" | "update" => self.install(),
                "cancel" => if let Some((d, ..)) = self.dl.take() {
                    self.m.send(Req::Cancel(d));            // отмена скачивания
                },
                "restart" => { let wt = self.of_view[&view].clone(); self.restart(&wt); }
                "level" => { self.level.insert(view, fields.level("level")); }
                open if open.starts_with("open:") => {
                    let (file, line) = parse(open);
                    let ed = self.cfg_editor();              // $EDITOR из настроек
                    self.m.send(Req::SessionSend {
                        session: fields.session("ctx"), submit: true,
                        text: format!("{ed} +{line} {file}\n"),
                    });
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn ensure_server(&mut self, wt: &str) {
        if self.srv.contains_key(wt) { return; }
        let Some(exe) = self.exe.clone() else { return self.install(); };
        let proc = self.m.send(Req::Spawn {
            command: vec![exe], cwd: wt.into(), stdin: true,
            framing: Framing::ContentLength,      // обрамление — забота хоста
        });
        let watch = self.m.send(Req::Watch {
            path: wt.into(), globs: vec!["**/*.rs".into()],
            exclude: self.cfg_excluded(), debounce_ms: 300,
        });
        self.srv.insert(wt.into(), Server::new(proc, watch));
        self.rpc(proc, "initialize", json!({ "rootUri": format!("file://{wt}") }));
        self.rpc(proc, "initialized", json!({}));
    }

    // Установка: три шага подряд, написанные подряд. Обрати внимание на цену —
    // на время двух коротких запросов панель не реагирует; сам файл в 200 МБ
    // идёт мимо памяти гостя и не блокирует ничего.
    fn install(&mut self) {
        let rel: Release = self.m.call(Req::Http(get(GH_LATEST))).json();
        let asset = rel.pick(molf::platform());      // os/arch из wasi:cli
        let sha = self.m.call(Req::Http(get(&asset.sha_url))).text();
        let id = self.m.send(Req::Download {
            url: asset.url, dest: "data/server".into(), unpack: Unpack::Auto,
            sha256: Some(sha.trim().into()), executable: true,
        });
        self.dl = Some((id, 0, asset.size));
    }

    fn restart_with_backoff(&mut self, proc: Id, code: i32) {
        let Some((wt, s)) = self.by_proc(proc) else { return };
        s.fails += 1;
        if s.fails > 5 {
            s.error = Some(t!("lsp-crashed", code = code));   // кнопка Restart на панели
            return;
        }
        let ms = (1000u64 << (s.fails - 1)).min(60_000);
        self.m.send(Req::Timer { ms, key: format!("retry:{wt}") });
    }

    fn repaint(&mut self) {
        for (&view, wt) in &self.of_view {
            let s = &self.srv[wt];
            let lvl = self.level.get(&view).copied().unwrap_or(Level::Warning);
            self.m.publish(view, ui::stack([
                self.dl.map(|(_, d, t)| ui::progress(d as f32 / t as f32)).into(),
                ui::row([ui::field("level"), ui::checkbox("errors"), ui::checkbox("warnings")]),
                ui::tree(group_by_file(&s.diags, lvl)),
                s.error.as_ref().map(|e| ui::row([ui::text(e), ui::button("restart")])).into(),
            ]));
            self.m.send(Req::Status { view, text: t!("diag-count", n = s.count(lvl)) });
        }
    }
}
```

### Семь требований задачи 1, по пунктам

1. **Скачивание с прогрессом, sha256, распаковка, `chmod`, кнопка обновления,
   отмена** — *выполнено*. Один запрос `download` у хоста: байты идут мимо
   памяти гостя, прогресс приходит письмами, отмена — `Cancel(id)`.
   Оговорка: хеш надо сначала забрать отдельным запросом (файл `*.sha256`) —
   это две строки, но две строки.
2. **Долгоживущий процесс, JSON-RPC по stdio с `Content-Length`, один сервер
   на worktree, два окна делят, гашение через 60 с** — *выполнено*. Процесс
   живёт у хоста и переживает что угодно, кроме смерти плагина; обрамление
   `Content-Length` делает хост (**добавление**: поле `framing` у `spawn`;
   считаю общим — три обрамления `lines | content-length | docker-mux`
   закрывают все пять задач). Без него автор держал бы буфер и разбирал
   заголовок сам — выполнимо, но это ровно тот класс кода, где ошибаются молча.
3. **Слежение за файлами** — *выполнено*, беру подписку хоста, не опрос.
   Цена подписки: платформенный наблюдатель в демоне и потолок inotify на
   больших деревьях; цена опроса — обход дерева каждые N с, на репозитории в
   50 тысяч файлов это заметный процент ядра постоянно. Подписка дешевле и
   всё равно нужна другим подсистемам molf.
4. **Панель: фильтр, дерево, клик → `send-text`, счётчик в полосе состояния
   каждого окна** — *выполнено*. Фильтр — состояние плагина, ключ —
   `ViewId`, поэтому у каждого окна свой; счётчик — `Req::Status { view, .. }`.
5. **Настройки на лету, перезапуск сервера** — *выполнено*, письмо `Config`.
6. **Backoff, максимум 5, кнопка Restart, отмена скачивания, переживание
   перезагрузки плагина и демона** — *выполнено*. Бинарник — файл в папке
   данных, он переживает всё. Оговорка: перезагрузка кода плагина **убивает
   запущенный сервер** (он принадлежит инстанции), и его придётся поднять
   заново — 1–2 с. В архитектуре B этого нет, см. ниже.
7. **Три окна, два worktree, два сервера, состояние не путается** —
   *выполнено* и естественно: одна инстанция, `HashMap<worktree, Server>`,
   представления — ключи. Это ровно та форма, которую задача просит, и она
   получается сама, без «одного runtime и нескольких представлений» как
   отдельного понятия.

## A.4. Что видит автор: задача 3 (`swarm`)

```rust
// Очередь задач для агентов. Очередь — файл на диске, он же состояние.
#[derive(Serialize, Deserialize, Default)]
struct Queue { tasks: Vec<Task> }

#[derive(Serialize, Deserialize)]
struct Task {
    id: u64, title: String, prompt: String, branch: String, agent: String,
    new_worktree: bool,
    label: String,         // "swarm:<id>" — по нему находим свою сессию после рестарта
    state: State,          // Pending | Running { session, cwd, since } | Stuck
                           // | Done { diff } | Failed(String) | Cancelled
}

fn main() {
    let m = molf::connect();
    let mut q: Queue = read_or_default("data/queue.json");
    let mut tail: HashMap<u64, VecDeque<String>> = HashMap::new();  // 20 строк на задачу
    let mut views: HashSet<ViewId> = HashSet::new();

    m.send(Req::Watch { path: "project/tasks.yaml".into(), debounce_ms: 300, .. });
    reconcile(&m, &mut q);        // пережили ли сессии перезапуск демона
    pump(&m, &mut q);             // добираем до max_parallel

    loop {
        let Ok(ev) = m.recv() else { return };   // плагин жив, даже когда панелей нет
        match ev {
            Event::Changed { .. } => import_yaml(&m, &mut q),   // свой крейт serde_yaml
            Event::ViewOpened { view, .. } => { views.insert(view); }
            Event::ViewClosed { view } => { views.remove(&view); }   // очередь НЕ трогаем
            Event::Agent { session, state } => {
                let Some(t) = q.by_session(session) else { continue };
                match state {
                    AgentState::Waiting => {
                        m.send(Req::Timer { ms: 600_000, key: format!("stuck:{}", t.id) });
                    }
                    AgentState::Done => {
                        let out = m.call(Req::Run { cmd: git(["diff", "--stat"]),
                                                    cwd: t.cwd() }).text();
                        t.state = State::Done { diff: out };
                        pump(&m, &mut q);
                    }
                    AgentState::Started => { t.touch(); }
                }
            }
            Event::TimerFired { key } => match key.split_once(':') {
                Some(("stuck", id)) => {
                    let t = q.get_mut(id);
                    if t.waiting_for() > Duration::from_secs(600) {
                        t.state = State::Stuck;
                        m.send(Req::Notify { text: t!("swarm-stuck", title = &t.title) });
                    }
                }
                Some(("kill", id)) => {                    // 5 с после Ctrl-C
                    let t = q.get_mut(id);
                    m.send(Req::SessionClose { session: t.session() });  // worktree оставляем
                    t.state = State::Cancelled;
                }
                _ => {}
            },
            Event::Frames { id, frames } => {              // живой хвост экрана сессии
                let buf = tail.entry(q.by_stream(id)).or_default();
                for f in frames { buf.push_back(String::from_utf8_lossy(&f).into()); }
                while buf.len() > 20 { buf.pop_front(); }
            }
            Event::Action { view, id, fields } => match id.as_str() {
                "add"    => q.tasks.push(Task::from_form(&fields)),
                "edit"   => q.get_mut(fields.u64("task")).apply(&fields),
                "delete" => q.remove(fields.u64("task")),
                "up"     => q.move_up(fields.u64("task")),
                "answer" => m.send(Req::SessionSend { session: q.session_of(fields.u64("task")),
                                                      text: fields.str("reply"), submit: true }),
                "stop"   => {
                    let t = q.get_mut(fields.u64("task"));
                    m.send(Req::Signal { session: t.session(), signal: Signal::Int });
                    m.send(Req::Timer { ms: 5_000, key: format!("kill:{}", t.id) });
                }
                "stop-all" => for t in q.running() { /* то же самое */ },
                "accept" => {
                    let t = q.get(fields.u64("task"));
                    m.call(Req::Run { cmd: git(["merge", &t.branch]), cwd: main_worktree() });
                }
                "reject" => {
                    let t = q.get(fields.u64("task"));
                    m.call(Req::Run { cmd: git(["worktree", "remove", "--force", &t.cwd()]), .. });
                }
                "reveal" => m.send(Req::Reveal { view, session: q.session_of(fields.u64("task")) }),
                "report" => fs::write("project/swarm-report.md", render_md(&q)).unwrap(),
                _ => {}
            },
            _ => {}
        }
        pump(&m, &mut q);
        save(&q);                                          // очередь на диске
        for &v in &views { m.publish(v, render(&q, &tail)); }   // оба окна видят одно
    }
}

// Запуск задачи — три шага подряд, написанные подряд, а не тремя обработчиками.
fn start(m: &molf::Mailbox, t: &mut Task) {
    let cwd = if t.new_worktree {
        let dir = format!("{}/../wt-{}", project_root(), t.branch);
        if !m.call(Req::Run { cmd: git(["worktree", "add", "-b", &t.branch, &dir]),
                              cwd: project_root() }).ok() {
            t.state = State::Failed(t!("swarm-worktree-failed")); return;
        }
        dir
    } else { project_root() };

    let session = m.call(Req::SessionCreate {
        cwd: cwd.clone(), command: agent_command(&t.agent), name: t.label.clone(),
    }).session();
    m.send(Req::SessionSend { session, text: t.prompt.clone(), submit: true });
    m.send(Req::SessionTail { session, lines: 20 });       // -> Frames
    t.state = State::Running { session, cwd, since: now() };
}

// После перезапуска демона: очередь с диска, сессии — по метке.
fn reconcile(m: &molf::Mailbox, q: &mut Queue) {
    let alive: HashMap<String, SessionId> = m
        .call(Req::SessionList { name_prefix: "swarm:".into() })
        .sessions().into_iter().map(|s| (s.name, s.id)).collect();
    for t in &mut q.tasks {
        if let State::Running { session, .. } = &mut t.state {
            match alive.get(&t.label) {
                Some(id) => { *session = *id; m.send(Req::SessionTail { session: *id, lines: 20 }); }
                None => t.state = State::Failed(t!("swarm-session-lost")),
            }
        }
    }
}
```

### Семь требований задачи 3, по пунктам

1. **YAML своим крейтом, слежение за файлом, форма добавления/правки/удаления/
   порядка** — *выполнено*. `serde_yaml` — чистый крейт, работает в wasm без
   всякого хоста. Перетаскивание — *с оговоркой*: в словаре узлов нет
   drag-and-drop, задача сама разрешает кнопки вверх/вниз, беру их.
2. **`git worktree add` → `sessions.create` → `send-text`, `max_parallel`,
   очередь переживает рестарт демона, плагин находит свои сессии** —
   *выполнено*. Три шага — три строки подряд; это то, чего сегодняшняя модель
   дать не может без разрезания на обработчики. Оговорка не про плагин, а про
   демон: находить сессию по метке можно только если сессии вообще переживают
   перезапуск демона; если нет — плагин честно помечает задачи прерванными
   (ветка `None` в `reconcile`).
3. **Статус по событиям агента и по таймауту, «застрял», кнопка «ответить»,
   `git diff --stat`, «принять»/«отклонить»** — *выполнено*.
4. **Живой вывод, последние 20 строк** — *выполнено* через `session-tail`
   (он уже есть в предполагаемом наборе `models.md`); кадры приходят письмами,
   кольцевой буфер на 20 строк — три строки кода.
5. **Две панели, одна очередь, «показать сессию» в своём окне** —
   *выполнено*: одна инстанция, `view` в письме `Reveal` называет окно.
6. **Отмена: Ctrl-C, через 5 с убить, worktree оставить; отмена всей очереди;
   закрытие панели ничего не останавливает** — *выполнено*, и последнее —
   бесплатно: плагин живёт не потому, что открыта панель, а потому, что он
   включён. В сегодняшней модели «очередь живёт, пока живёт плагин» требует
   владельца `runtime` и объяснения, чем он отличается от `view`.
7. **Экспорт отчёта в Markdown в проект** — *выполнено*, `std::fs::write` в
   объявленный в манифесте каталог проекта.

## A.5. Что видит автор: задача 5 (`docker`)

```rust
struct Docker {
    m: molf::Mailbox,
    host: String,                                  // DOCKER_HOST
    events: Option<Id>,
    boxes: BTreeMap<String, Container>,
    logs: HashMap<String, (Id, VecDeque<String>)>,     // 5000 строк на контейнер
    stats: HashMap<String, (Id, VecDeque<(f32, f32)>)>, // 300 точек = 5 минут
    picked: HashMap<ViewId, HashSet<String>>,          // метрики выбираются в окне
    views: HashSet<ViewId>,
    backoff: u32,
}

fn main() {
    let m = molf::connect();
    let mut d = Docker::new(m);
    loop {
        let Ok(ev) = d.m.recv() else { return };
        d.on(ev);
        d.repaint();
    }
}

impl Docker {
    // Engine API по unix-сокету: это транспорт запроса, а не отдельный API.
    // Хост умеет ходить на unix:// так же, как на https://.
    fn connect_events(&mut self) {
        self.events = Some(self.m.send(Req::Http {
            url: format!("{}/v1.45/events", self.host),   // unix:///var/run/docker.sock
            stream: true, framing: Framing::JsonLines, timeout: None,
        }));
    }

    fn on(&mut self, ev: Event) {
        match ev {
            Event::Started { .. } => {
                self.host = cfg_str("docker_host");
                self.refresh_list();
                self.connect_events();
            }
            Event::Frames { id, frames } => {
                if Some(id) == self.events {
                    self.backoff = 0;
                    for f in frames { self.apply_event(json(&f)); }   // без опроса
                } else if let Some(c) = self.log_owner(id) {
                    let buf = &mut self.logs.get_mut(&c).unwrap().1;
                    for f in frames { buf.push_back(decode(&f)); }    // кадр уже разобран
                    while buf.len() > 5000 { buf.pop_front(); }       // из docker-mux
                } else if let Some(c) = self.stat_owner(id) {
                    let buf = &mut self.stats.get_mut(&c).unwrap().1;
                    for f in frames { buf.push_back(cpu_mem(json(&f))); }
                    while buf.len() > 300 { buf.pop_front(); }        // окно 5 минут
                }
            }
            // Сеть отвалилась: переподключение с backoff, без спама.
            Event::Failed { id, .. } | Event::Exited { id, .. } if Some(id) == self.events => {
                let ms = (1000u64 << self.backoff.min(6)).min(60_000);
                self.backoff += 1;
                self.m.send(Req::Timer { ms, key: "reconnect".into() });
            }
            Event::TimerFired { key } if key == "reconnect" => self.connect_events(),
            Event::Config { .. } => {                      // смена DOCKER_HOST
                self.stop_all_streams();
                self.host = cfg_str("docker_host");
                self.refresh_list();
                self.connect_events();
            }
            Event::ViewOpened { view, .. } => { self.views.insert(view); }
            Event::ViewClosed { view } => {
                self.views.remove(&view);
                self.picked.remove(&view);
                if self.views.is_empty() { self.stop_all_streams(); }  // последняя панель
                else { self.sync_stats(); }
            }
            Event::Action { view, id, fields } => match id.as_str() {
                "start" | "stop" | "restart" | "remove" => {
                    self.m.send(Req::Http { url: self.api(&format!(
                        "/containers/{}/{id}", fields.str("c"))), method: Post, .. });
                }
                "shell" => {
                    let s = self.m.call(Req::SessionCreate {
                        cwd: project_root(), name: format!("docker:{}", fields.str("c")),
                        command: vec!["docker".into(), "exec".into(), "-it".into(),
                                      fields.str("c"), "sh".into()],
                    }).session();
                    self.m.send(Req::Reveal { view, session: s });     // в своё окно
                }
                "logs" => {
                    let c = fields.str("c");
                    let s = self.m.send(Req::Http {
                        url: self.api(&format!("/containers/{c}/logs?follow=1&stdout=1&stderr=1")),
                        stream: true, framing: Framing::DockerMux, timeout: None,
                    });
                    self.logs.insert(c, (s, VecDeque::new()));
                }
                "metric" => {                              // выбор метрик — per-view
                    self.picked.entry(view).or_default().toggle(fields.str("c"));
                    self.sync_stats();
                }
                "up" | "down" => {
                    self.m.send(Req::Spawn {
                        command: vec!["docker".into(), "compose".into(), id.into()],
                        cwd: compose_dir(), framing: Framing::Lines, stdin: false,
                    });
                }
                _ => {}
            },
            _ => {}
        }
    }

    // Поток stats открыт ровно для тех контейнеров, что выбраны хоть в одном окне.
    fn sync_stats(&mut self) {
        let want: HashSet<String> = self.picked.values().flatten().cloned().collect();
        for c in want.difference(&self.stats.keys().cloned().collect()) {
            let s = self.m.send(Req::Http {
                url: self.api(&format!("/containers/{c}/stats?stream=1")),
                stream: true, framing: Framing::JsonLines, timeout: None });
            self.stats.insert(c.clone(), (s, VecDeque::new()));
        }
        for c in self.stats.keys().cloned().filter(|c| !want.contains(c)) {
            self.m.send(Req::Cancel(self.stats.remove(&c).unwrap().0));
        }
    }

    fn repaint(&self) {
        for &v in &self.views {
            let picked = self.picked.get(&v).cloned().unwrap_or_default();
            self.m.publish(v, ui::tabs([
                ("containers", ui::table(self.boxes.values())),
                ("metrics", ui::stack(picked.iter().map(|c| ui::stack([
                    ui::text(c),
                    ui::sparkline(self.stats[c].1.iter().map(|p| p.0)),   // CPU%
                    ui::sparkline(self.stats[c].1.iter().map(|p| p.1)),   // память
                ])))),
                ("logs", ui::tabs(self.logs.iter().map(|(c, (_, b))| (c, ui::list(b))))),
            ]));
        }
    }
}
```

### Семь требований задачи 5, по пунктам

1. **Unix-сокет `/var/run/docker.sock`, `DOCKER_HOST`, контексты** —
   *выполнено*, и это заметное преимущество: в `models.md` честно написано, что
   в WASI 0.2 unix-сокета нет, и задача скатывается на `docker` CLI. Здесь
   транспорт — не возможность гостя, а **поле запроса**: `unix://…` для хоста
   такой же адрес, как `https://…` (**добавление**: схема `unix:` в `http`;
   считаю общим — так живут docker, podman, systemd, containerd, много чего).
   Цена CLI-варианта, если добавления не будет: нет потокового `/events` без
   `docker events` отдельным процессом, нет `stats?stream=1` без парсинга
   таблицы, и зависимость от наличия CLI нужной версии.
2. **Список и поток `/events` без опроса, переподключение с backoff** —
   *выполнено*. Долгоживущий chunked-ответ живёт часами: для хоста это
   обычный поток, для гостя — письма.
3. **Действия и `docker exec -it` сессией molf** — *выполнено*.
4. **Логи `follow=1` с мультиплексированным заголовком, вкладка на контейнер,
   5000 строк, поиск, пауза** — *выполнено*; 8-байтный заголовок режет хост
   (**добавление** `docker-mux`, **частное** — это единственный его
   потребитель; честная альтернатива — не добавлять, отдавать сырые куски и
   разбирать 20 строками в плагине; я бы так и сделал, а `content-length` и
   `lines` оставил, потому что они общие).
5. **Метрики графиком** — *с оговоркой*: в словаре UI графика нет. Нужен узел
   `sparkline { values: list<f32>, min, max }` (**добавление**, общее: любые
   метрики, любые плагины; цена — один тип узла и рисовалка строк на 30 строк
   в GPUI). Без него — *невыполнимо как график*, остаётся таблица чисел.
6. **Compose с живым выводом** — *выполнено*, процесс с обрамлением `lines`.
7. **Три окна, одна панель, выбор метрик per-view, гашение потоков при
   закрытии последней панели, переподключение при смене настройки** —
   *выполнено*. «Одно и то же в трёх окнах» получается само: состояние одно,
   потому что инстанция одна.

## A.6. Хост: что он должен уметь

**Ядро — тридцать строк.** Поток на инстанцию, синхронный wasmtime, ящик на
`Mutex + Condvar`:

```rust
// Это весь «движок плагинов». Всё остальное — реализация возможностей.
let mut store = Store::new(&engine, ctx);
store.limiter(|c| &mut c.limits);
store.set_epoch_deadline(budget);
let cmd = Command::instantiate(&mut store, &component, &linker)?;
cmd.wasi_cli_run().call_run(&mut store)?;     // вернётся, когда плагин кончится
```

Импорт `recv` ждёт на условной переменной и при возврате **перевзводит
эпоху**; импорт `send` кладёт запрос в очередь демона и возвращается. Всё.

Ни `call_async`, ни файберов, ни `run_concurrent`, ни `LocalPool`, ни
`futures`. **A6 («демон без async-рантайма») не просто сохраняется — A
единственная из четырёх моделей, которая его сохраняет:** модели 1 и 3 требуют
асинхронного хоста по построению, модель 2 требует реактора для pollable'ов.

Новой механики, помимо самих возможностей (они нужны в любой модели):

- **Мультиплексор ящика.** Всё, что хост хочет сказать плагину, кладётся в
  одну очередь. Нужны полосы приоритета: события интерфейса вперёд кадров
  потоков, иначе поток логов на 10 тысяч строк в секунду задержит нажатие
  кнопки. Одна очередь на плагин с двумя полосами — десяток строк.
- **Политика переполнения на поток.** У каждого потока в запросе — `backpressure`
  (хост перестаёт читать источник) или `drop-oldest` (для хвостов экрана и
  логов, где важно последнее). Без этого медленный гость надувает память демона.
- **Обрамители.** `raw | lines | content-length` общие; `docker-mux` частный
  (я бы его не брал, см. выше). Это то, что позволяет держать **один** ящик
  вместо `poll` по многим потокам, — не украшение, а несущая часть.
- **Кэш последнего снимка на представление.** Чтобы reconnect и открытие
  второго окна перерисовались мгновенно, не дожидаясь, пока плагин освободится.
- **Журнал запросов.** Раз всё — типизированные варианты, журнал получается
  даром: «плагин `lsp-diag`: запустил `rust-analyzer` в /path», «сходил на
  `api.github.com`», «создал сессию». Панель «что плагин делает и куда ходит» —
  это просто отрисовка журнала. В моделях 1–3 то же возможно, но там часть
  действий уходит через WASI мимо журнала, и это надо инструментировать
  отдельно (см. ниже).

**Надзор.** Четыре правила, все проверены спайком:

| ситуация | чем ловим | замерено |
|---|---|---|
| счётная петля в госте | эпоха; дедлайн **перевзводится при каждом возврате из импорта**, поэтому простаивающий плагин не трапится никогда | петля срублена за 490 мс при бюджете 500 мс; простой 2 с (100 тиков) — жив и отвечает |
| гость висит в блокирующем импорте (ждёт почту) | флаг остановки + `notify_all`, импорт возвращает `Err` → трап → раскрутка | **173 мкс** |
| гость висит в долгой операции хоста (30 с) | то же самое | **131 мкс** |
| гость не читает почту, а письма копятся | счётчик «не читал N секунд» → значок «не отвечает» на панели → убийство | механика тривиальна, порог не подбирал |

Убийство в 0,1–0,2 мс против 50 мс на дроп future в моделях 1–3 — и без
асинхронного рантайма. **Условие корректности одно: каждый блокирующий импорт
обязан уметь проснуться по флагу.** Их у нас ровно один (`recv`) плюс те
операции, которые мы решим делать синхронно внутри импорта; дисциплина
маленькая и проверяемая одним тестом.

**Единственная дыра** — гость, заблокированный в вызове, который мы не
контролируем: `wasi:filesystem` на повисшем NFS. Прервать нельзя, поток
приходится бросить и поднять новую инстанцию (память утечёт до перезапуска
демона). Дыра ровно та же, что сегодня (PL4, «эпохи туда не дотягиваются») и
та же во всех трёх моделях: дроп future не разблокирует системный вызов.

**Лимиты.** `StoreLimits` на память как сейчас. Плюс два рычага, которых в
других моделях нет: потолок частоты `send` и — самое приятное — **троттлинг
задержкой почты**. Плагин, который жрёт процессор, можно не убивать, а
притормозить, просто отдавая ему письма реже. Одна ручка, ноль нового
механизма.

**Несколько окон и reconnect.** Одна инстанция на плагин, представления —
данные в письмах. Плагин держит состояние по `ViewId`, а переживающее
reconnect — по устойчивому `key` окна (как в PL23). Reconnect для плагина —
это `view-closed` и `view-opened`; ничего восстанавливать не надо, состояние
никуда не девалось. Хост дорисовывает из кэша снимков, поэтому панель не
мигает, даже если плагин в этот момент занят.

**Акторы (по желанию).** `actor-spawn(role, args)` поднимает вторую инстанцию
того же `.wasm` со своим ящиком и своим потоком; общение — письмами через
хост. Зачем: параллельность (счётная работа не морозит панель), изоляция
(упал актор — не упал плагин), и место, куда посадить крейт, который хочет
владеть соединением и блокироваться в нём. Замерено: **32 инстанции
поднимаются за 2 мс, стоят 4,3 МБ на всех (≈135 КБ на штуку вместе со стеком
потока), гасятся за 1,6 мс; четыре инстанции честно считают параллельно на
четырёх потоках** (4 × 20 000 обменов за 139 мс против 122 мс у одной). Это
Erlang/OTP и Lunatic в миниатюре, и это **не обязательный** слой: три задачи
выше решены без единого актора.

## A.7. Что ломает из закреплённого и чем платим

| закреплено | что с ним | чем платим |
|---|---|---|
| D4/D5: плагин — один `.wasm`, компонентная модель | **цело**. Это по-прежнему компонент, просто экспортирует `wasi:cli/run` вместо `handle`/`render` | — |
| D30: контракт на WIT | **цело**. `request`/`event` — обычные варианты WIT, Canonical ABI, опечатка — ошибка компиляции | контракт становится «одно письмо» вместо семи интерфейсов; версионируется целиком |
| «снимок данными, рисует хост» | **цело** | меняется направление: снимок толкает гость. Хост теряет право перерисовать по требованию → нужен кэш снимков |
| «хост в демоне» (D24, D43) | **цело**, и даже лучше: письма — это уже провод, переслать плагин на другую машину становится тривиально | — |
| A6: демон без async-рантайма | **цело и подтверждено спайком** | — |
| **PL3 / D38: «ни один импорт не ждёт», `block_on` запрещён** | **сломано намеренно** | это главная поломка. Основание: посылка замера («хост зовёт экспорты, вызовов несколько») исчезает вместе с экспортами. Цена — автор может заморозить **свою** панель; хост показывает «не отвечает» и даёт убить |
| PL16: `LocalPool` в SDK | **не нужен** | SDK худеет |
| PL22/PL25: четыре срока жизни и владельцы эффектов | **сломано**: остаются два — плагин (и актор) и представление как данные | теряем автоматическую уборку «по концу вызова»: если плагин забыл погасить поток, он живёт до смерти плагина. Взамен исчезают журнал эффектов, `settled`, дедупликация, атомарность отмены — четыре допущения спеки, не проверенные ни одним спайком |
| PL4: WASI только файлы | **расширено**: часы, случайные числа, `wasi:http` и `wasi:sockets` по декларации | хост обязан инструментировать **свои** реализации WASI, иначе часть походов пройдёт мимо журнала. `socket_addr_check` в `WasiCtxBuilder` для этого есть (читал исходник `wasmtime-wasi-48.0.1/src/ctx.rs:398`) |
| D44: сеть своим типизированным импортом | **сохраняется как основной путь** (письмо `http`), `wasi:http` — дополнительный для «принеси свою либу» | `wasmtime-wasi-http` даже в синхронном варианте внутри крутит tokio — это написано в шапке `wasmtime-wasi-http-48.0.1/src/p2/mod.rs:43–48`. То есть «принеси свою либу поверх `wasi:http`» тащит в демон tokio-рантайм, а наш собственный `http` письмами — нет. Честная развилка: дать `wasi:http` только по декларации и знать, что за неё платим рантаймом |

**Ещё две цены, которые надо назвать вслух:**

1. **Плагин всегда в памяти.** Включённый плагин — это поток и инстанция,
   даже когда ни одной панели не открыто. Замерено: 135 КБ на пустую
   инстанцию; реальный плагин с кучей — единицы мегабайт. Это ровно то, чего
   владелец хотел («не мёртв между вызовами»), но это цена.
2. **`call` — заряженное ружьё.** Автор, написавший `m.call(долгий_запрос)`,
   морозит свою панель на это время. SDK ставит короткий дедлайн по
   умолчанию, хост рисует «занят» через 200 мс, но соблазн остаётся. Это
   плата за право писать линейно — и это тот же компромисс, который принят в
   Obsidian и VS Code.

## A.8. Что проверено и что нет

**Проверено спайком** `scratchpad/free-spike/` (wasmtime 48.0.1, wit-bindgen
0.51, `wasm32-wasip2`, синхронный хост, поток на инстанцию):

- bin-крейт с обычным `fn main()` **и** собственным WIT-миром импортов
  собирается под `wasm32-wasip2` и инстанцируется как компонент; `println!`
  доходит до хоста; `std::fs` в preopen работает **изнутри живого цикла**.
- Обмен «письмо туда — письмо обратно»: **5,3–6,1 мкс**. Размер кадра почти
  не влияет: 256 Б — 5,3 мкс, 4 КБ — 7,3 мкс, 64 КБ — 13,3 мкс (≈4,9 ГБ/с).
  То есть «всё — сообщения» стоит дёшево: поток логов Docker на 10 000 строк
  в секунду — это около 6 % одного ядра, а не проблема.
- Убийство гостя, припаркованного в `recv`: **173 мкс**; припаркованного в
  30-секундной операции хоста: **131 мкс**. Через трап из импорта, синхронно,
  без файберов.
- Эпоха рубит счётную петлю за 490 мс при бюджете 25 тиков по 20 мс; **при
  перевзводе дедлайна на каждом возврате из импорта простаивающий два
  секунды гость не трапится** — это тот трюк, без которого «долгоживущий
  блокирующийся плагин» и «эпоха» несовместимы.
- 32 инстанции: подъём 2,06 мс, +4,3 МБ RSS на все, уборка 1,6 мс.
  4 инстанции параллельно на 4 потоках дают почти линейное ускорение.
- Мягкое закрытие: гость видит ошибку из `recv`, выходит из `main` сам,
  `call_run` возвращает `Ok`.

**Не проверял:**

- Вариант WIT с большими `variant` и ресурсами: мерил на строках. Учитывая
  13 мкс на 64 КБ, копирование — не узкое место, но точных чисел нет.
- `wasi:http` и `wasi:sockets` **изнутри синхронного хоста** реальным
  крейтом (`wstd`, `waki`, `std::net`). `add_to_linker_sync` у обоих есть
  (читал `wasmtime-wasi-http-48.0.1/src/p2/mod.rs`), но живого запроса не делал.
- Поведение при обрыве соединения окна во время публикации снимка.
- Троттлинг задержкой почты как рабочую защиту — только рассуждение.
- Порог «не читал почту N секунд» — не подбирал.

## A.9. Сравнение с тремя моделями

| ось | модель 1 (файбер) | модель 2 (свой event loop) | модель 3 (нативный async) | **A** |
|---|---|---|---|---|
| хост зовёт в гостя | да, постоянно | один раз | да, конкурентно | **никогда** |
| нужен async-рантайм в демоне | да | да (реактор) | да | **нет** (замерено) |
| понятий у автора | вызов, операция, владелец, поколение, рабочая инстанция, `LocalPool` | реактор, pollable, `spawn`, `Rc<RefCell>` | `async`-экспорты, реентерабельность, `RefCell` на каждый доступ | **письмо и цикл** |
| как автор ждёт | не ждёт; режет на события | `poll` по многим pollable через `wstd` | `await` | `recv()` |
| `select` по нескольким источникам | нет | **да, автор пишет сам** | да | **нет: мультиплексирует хост** |
| интерфейсов в WIT | ~8 + 2 экспорта | ~8 + 1 экспорт | ~8 async | **1 интерфейс, 2 функции** |
| долгая работа | рабочие инстанции (отдельный механизм) | в том же цикле | `wit_bindgen::spawn` без хендла | письмо хосту, свой код или актор |
| убийство зависшего | дроп future, **50 мс** | дроп `run()` | дроп future | **трап из импорта, 0,13–0,17 мс** |
| параллельность внутри плагина | нет (или рабочие инстанции) | **нет: один поток на все плагины** | нет (стор один) | **есть: актор = поток** (замерено) |
| «принеси свою либу» | работает | работает | **теряет конкурентность** | работает; за `wasi:http` платим tokio |
| unix-сокет (задача 5) | нет в WASI | нет в WASI | нет в WASI | **есть: транспорт — поле запроса** |
| зрелость рантайма | ок | ок | «very incomplete», сломанный wit-bindgen, открытые issue на таймауты | **самое скучное, что бывает: синхронный вызов** |
| отладка | только через хост | только через хост | только через хост | плюс `println!` в журнал |

**Где A хуже.** Одно место, и оно настоящее: **модель 1 даёт хосту жёсткий
дедлайн на каждый вход в гостя, а A — нет.** В модели 1 «панель плагина не
может зависнуть дольше секунды» — это свойство конструкции. В A это
дисциплина автора плюс сторож. Если для molf важнее всего, чтобы **интерфейс
никогда не подвисал**, — это аргумент за модель 1 или за B ниже. Если важнее,
чтобы **автор мог написать то, что хочет**, — за A.

Второе, помельче: в моделях 1 и 3 хост решает, когда звать `render`, и может
не звать; в A публикует гость, и хост вынужден коалесить лишние публикации
(16 мс) — механика простая, но лишняя.

---

# B. «Трубы и редьюсер»

## B.1. Суть в десяти строках

1. Плагин экспортирует **одну** функцию: `update(событие) -> команды`.
   Ни цикла, ни потока, ни ожидания.
2. Он никогда ничего не ждёт — потому что ждать ему нечем: всё, что умеет
   ждать, находится у хоста.
3. Всё долгоживущее — **труба**, которую держит хост: процесс, поток HTTP,
   unix-сокет, наблюдатель файлов, таймер, скачивание, хвост экрана сессии.
4. Трубу создаёт команда `ensure(имя, описание)`, где **имя выбирает плагин**.
   Хост сверяет желаемое с текущим: труба с прежним именем и прежним описанием
   продолжает жить, с изменившимся — пересоздаётся, пропавшая из желаемого —
   гасится. Это сверка состояний, как в Kubernetes или в React.
5. Данные из труб приходят кадрами в `update` — **пачками**, чтобы не звать
   гостя на каждую строчку.
6. Политики живучести — поля описания трубы, а не код плагина: `restart`,
   `backoff`, `tries`, `linger_ms`, `debounce_ms`, `sha256`, `framing`.
7. Состояние живёт в памяти инстанции между вызовами; то, что должно пережить
   перезагрузку кода, уезжает командой `save`.
8. Интерфейс — команда `publish(view, снимок)`.
9. Надзор тривиален и герметичен: вызов короткий по построению, дедлайн 50 мс,
   эпоха против счётных петель, ресурсы именованы и принадлежат хосту.
10. Труба переживает **перезагрузку кода плагина**: хост её держит, имя
    прежнее — сервер не гасится, скачивание не начинается заново.

Родословная: Elm и Redux (модель, обновление, эффекты как данные),
декларативные языковые серверы Zed, сверка желаемого из Kubernetes, «тяжёлое
держит хост» из Raycast и Obsidian.

## B.2. Что видит автор: задача 1 (`lsp-diag`)

```rust
molf::plugin!(LspDiag);

#[derive(Default, Serialize, Deserialize)]
struct LspDiag {
    exe: Option<String>,
    install: Install,                       // машина состояний установки
    srv: HashMap<String, Server>,
    of_view: HashMap<ViewId, String>,
    level: HashMap<ViewId, Level>,
}

enum Install { Idle, AskingRelease, AskingSha { asset: Asset }, Downloading, Ready }

impl molf::Plugin for LspDiag {
    fn update(&mut self, ev: Event, out: &mut Out) {
        match ev {
            // Перезагрузка кода плагина: трубы у хоста живы, сервер не гас.
            Event::Started { saved, pipes } => {
                *self = decode(saved);
                self.adopt(pipes);          // хост перечислил, что уже держит
            }
            Event::ViewOpened { view, ctx } => {
                self.of_view.insert(view, ctx.worktree.clone());
                let Some(exe) = self.exe.clone() else { return self.start_install(out) };
                // Идемпотентно: если труба с этим именем уже есть — ничего не делает.
                out.ensure(format!("lsp:{}", ctx.worktree), Spec::Process {
                    command: vec![exe], cwd: ctx.worktree.clone(),
                    framing: Framing::ContentLength,
                    // Перезапуск, backoff, потолок попыток — политика хоста, не код плагина.
                    restart: Restart::Backoff { base_ms: 1000, max_ms: 60_000, tries: 5 },
                    linger_ms: 60_000,      // гасить через минуту после того, как станет не нужна
                });
                out.ensure(format!("fs:{}", ctx.worktree), Spec::Watch {
                    path: ctx.worktree.clone(), globs: vec!["**/*.rs".into()],
                    exclude: cfg_excluded(), debounce_ms: 300,
                });
            }
            Event::ViewClosed { view } => {
                let wt = self.of_view.remove(&view).unwrap();
                if !self.of_view.values().any(|w| *w == wt) {
                    out.drop(format!("lsp:{wt}"));      // хост погасит через linger_ms
                    out.drop(format!("fs:{wt}"));
                }
            }
            // Труба поднялась (впервые или после падения) — шлём рукопожатие.
            Event::PipeStarted { key } if key.starts_with("lsp:") => {
                out.write(&key, lsp_frame("initialize", json!({ "rootUri": root(&key) })));
                out.write(&key, lsp_frame("initialized", json!({})));
            }
            Event::PipeFailed { key, tries, error } => {
                self.srv.entry(wt_of(&key)).or_default().error = Some(error);  // после 5 попыток
            }
            // Кадры приходят пачкой: один вызов на пачку, а не на кадр.
            Event::Frames { key, frames } => {
                for f in frames { self.on_lsp(&key, serde_json::from_slice(&f).unwrap()); }
            }
            Event::Changed { key, paths } => {
                for p in paths { out.write(&lsp_of(&key), lsp_frame("didChange", ...)); }
            }
            // Установка: то, что в A было тремя строками подряд, здесь — три случая.
            Event::Reply { key, body } if key == "gh:release" => {
                let asset = pick(json(&body), molf::platform());
                out.once("gh:sha", Spec::Http { url: asset.sha_url.clone(), .. });
                self.install = Install::AskingSha { asset };
            }
            Event::Reply { key, body } if key == "gh:sha" => {
                let Install::AskingSha { asset } = &self.install else { return };
                out.ensure("dl", Spec::Download {
                    url: asset.url.clone(), dest: "data/server".into(),
                    unpack: Unpack::Auto, sha256: Some(text(&body)), executable: true,
                });
                self.install = Install::Downloading;
            }
            Event::Progress { key, done, total } => self.progress = Some((done, total)),
            Event::Done { key, path } if key == "dl" => {
                self.exe = Some(path); self.install = Install::Ready;
                for wt in self.worktrees() { out.replace(format!("lsp:{wt}"), ..); }
            }
            Event::Config { .. } => { self.exe = cfg_path().or(self.exe.take());
                                      for wt in self.worktrees() { out.replace(format!("lsp:{wt}"), ..); } }
            Event::Action { view, id, fields } => match id.as_str() {
                "install" | "update" => self.start_install(out),
                "cancel"  => out.drop("dl"),                   // отмена скачивания
                "restart" => out.replace(format!("lsp:{}", self.of_view[&view]), ..),
                "level"   => { self.level.insert(view, fields.level("level")); }
                o if o.starts_with("open:") => out.session_send(fields.session("ctx"),
                                                                editor_line(o), true),
                _ => {}
            },
            _ => {}
        }
        out.save(encode(self));
        for (&v, wt) in &self.of_view {
            out.publish(v, self.render(v, wt));
            out.status(v, t!("diag-count", n = self.count(v)));
        }
    }
}

fn start_install(&mut self, out: &mut Out) {
    out.once("gh:release", Spec::Http { url: GH_LATEST.into(), .. });
    self.install = Install::AskingRelease;
}
```

### Семь требований задачи 1, по пунктам

1. **Скачивание, прогресс, sha256, распаковка, обновление, отмена** —
   *выполнено*, и чуть лучше, чем в A: скачивание — именованная труба, поэтому
   **переживает перезагрузку кода плагина**, а не начинается заново. Оговорка:
   цепочка «релиз → хеш → скачать» разложена на три случая `match` вместо трёх
   строк подряд. Это главная плата модели и здесь она видна невооружённым глазом.
2. **Долгоживущий сервер, `Content-Length`, один на worktree, два окна делят,
   гашение через 60 с** — *выполнено, и лучше всех*: и «один на worktree», и
   «60 секунд» — это **имя трубы** и **поле `linger_ms`**, а не код и не таймер
   в плагине. Перезагрузка плагина сервер не роняет.
3. **Слежение за файлами** — *выполнено*, труба `Watch` с дебаунсом у хоста.
4. **Панель, фильтр, дерево, клик, счётчик в каждом окне** — *выполнено*.
5. **Настройки на лету** — *выполнено*: `replace` трубы с новым описанием.
6. **Backoff, максимум 5, кнопка Restart** — *выполнено* и это не код плагина:
   `Restart::Backoff { tries: 5 }`. Плагин лишь получает `PipeFailed` и рисует
   ошибку. Переживание перезагрузки — см. п. 1.
7. **Три окна, два worktree, два сервера** — *выполнено*: два имени труб.

## B.3. Что видит автор: задача 3 (`swarm`)

```rust
molf::plugin!(Swarm);

impl molf::Plugin for Swarm {
    fn update(&mut self, ev: Event, out: &mut Out) {
        match ev {
            Event::Started { saved, pipes } => {
                self.q = read_or_default("data/queue.json");
                self.adopt(pipes);
                // Сессии не трубы: спрашиваем хост и ждём ответа письмом.
                out.once("sessions", Spec::SessionList { name_prefix: "swarm:".into() });
                out.ensure("yaml", Spec::Watch { path: "project/tasks.yaml".into(), .. });
            }
            Event::Reply { key, body } if key == "sessions" => {
                self.reconcile(sessions(&body));       // кто пережил рестарт демона
                self.pump(out);
            }
            Event::Changed { key, .. } if key == "yaml" => self.import_yaml(out),
            Event::Agent { session, state } => {
                let t = self.q.by_session_mut(session);
                match state {
                    AgentState::Waiting => out.ensure(format!("stuck:{}", t.id),
                                                      Spec::Timer { ms: 600_000, once: true }),
                    AgentState::Done => out.once(format!("diff:{}", t.id),
                                                 Spec::Run { cmd: git(["diff","--stat"]), cwd: t.cwd() }),
                    AgentState::Started => t.touch(),
                }
            }
            Event::Reply { key, body } if key.starts_with("diff:") => {
                self.q.get_mut(id_of(&key)).state = State::Done { diff: text(&body) };
                self.pump(out);
            }
            Event::Fired { key } if key.starts_with("stuck:") => {
                self.q.get_mut(id_of(&key)).state = State::Stuck;
                out.notify(t!("swarm-stuck", title = self.q.title(id_of(&key))));
            }
            Event::Fired { key } if key.starts_with("kill:") => {
                out.session_close(self.q.session_of(id_of(&key)));      // worktree оставляем
            }
            Event::Frames { key, frames } if key.starts_with("tail:") => {
                let buf = self.tail.entry(id_of(&key)).or_default();
                for f in frames { buf.push_back(line(&f)); }
                while buf.len() > 20 { buf.pop_front(); }
            }
            Event::Action { view, id, fields } => match id.as_str() {
                "add" => { self.q.tasks.push(Task::from_form(&fields)); self.pump(out); }
                "stop" => {
                    let t = self.q.get(fields.u64("task"));
                    out.session_signal(t.session(), Signal::Int);
                    out.ensure(format!("kill:{}", t.id), Spec::Timer { ms: 5_000, once: true });
                }
                "accept" => out.once(format!("merge:{}", fields.u64("task")),
                                     Spec::Run { cmd: git(["merge", &branch]), cwd: main_worktree() }),
                "reveal" => out.reveal(view, self.q.session_of(fields.u64("task"))),
                "report" => out.write_file("project/swarm-report.md", render_md(&self.q)),
                _ => {}
            },
            _ => {}
        }
        out.save_file("data/queue.json", encode(&self.q));
        for &v in &self.views { out.publish(v, self.render()); }
    }

    // Запуск задачи: та же цепочка, что в A, но как три шага машины состояний.
    fn pump(&mut self, out: &mut Out) {
        while self.running() < cfg_num("max_parallel", 3) {
            let Some(t) = self.q.next_pending_mut() else { return };
            if t.new_worktree {
                out.once(format!("wt:{}", t.id), Spec::Run {
                    cmd: git(["worktree", "add", "-b", &t.branch, &t.dir()]), cwd: project_root() });
                t.state = State::MakingWorktree;      // ждём Reply "wt:<id>"
            } else {
                out.once(format!("sess:{}", t.id), Spec::SessionCreate {
                    cwd: project_root(), command: agent_command(&t.agent), name: t.label.clone() });
                t.state = State::Creating;
            }
        }
    }
    // ... Reply "wt:<id>" -> SessionCreate; Reply "sess:<id>" -> send-text + tail-труба
}
```

### Семь требований задачи 3, по пунктам

1. **YAML своим крейтом, слежение, форма, порядок** — *выполнено*
   (`serde_yaml` — чистый крейт, работает). Перетаскивание — *с оговоркой*,
   как и в A: кнопки вверх/вниз.
2. **`git worktree add` → `create` → `send-text`, `max_parallel`, очередь на
   диске, поиск своих сессий** — *выполнено*, но цепочка из трёх шагов стала
   машиной из трёх состояний (`MakingWorktree`, `Creating`, `Running`) и трёх
   веток `Reply`. Кода примерно вдвое больше, чем в A, и это то место, где
   автор ошибётся молча: забыл ветку — задача навсегда зависла в состоянии.
3. **События агента, таймаут 10 минут, «ответить», `diff --stat`,
   принять/отклонить** — *выполнено*; таймаут — именованная труба-таймер,
   и её не надо гасить руками при смене состояния: она перезаписывается по имени.
4. **Живой вывод, последние 20 строк** — *выполнено*, труба `session-tail`,
   кадры пачками.
5. **Две панели, одна очередь, «показать сессию» в своём окне** — *выполнено*.
6. **Отмена Ctrl-C → 5 с → убить, отмена очереди, закрытие панели ничего не
   останавливает** — *выполнено*, и последнее буквально бесплатно: трубы
   принадлежат плагину, а не представлению, и живут, пока плагин включён.
7. **Экспорт Markdown** — *выполнено* командой `write_file` (в B плагин не
   пишет файлы сам — это команда, иначе появилось бы место, где он может
   заблокироваться).

## B.4. Что видит автор: задача 5 (`docker`)

```rust
impl molf::Plugin for Docker {
    fn update(&mut self, ev: Event, out: &mut Out) {
        match ev {
            Event::Started { saved, pipes } => { *self = decode(saved); self.adopt(pipes);
                                                 self.wire(out); }
            Event::Config { .. } => { self.host = cfg_str("docker_host"); self.wire(out); }
            Event::Frames { key, frames } => match kind(&key) {
                Kind::Events => for f in frames { self.apply(json(&f)) },
                Kind::Log(c) => { let b = self.logs.entry(c).or_default();
                                  for f in frames { b.push_back(decode_mux(&f)) }
                                  while b.len() > 5000 { b.pop_front(); } }
                Kind::Stat(c) => { let b = self.stats.entry(c).or_default();
                                   for f in frames { b.push_back(cpu_mem(json(&f))) }
                                   while b.len() > 300 { b.pop_front(); } }
            },
            Event::ViewOpened { view, .. } => { self.views.insert(view); self.wire(out); }
            Event::ViewClosed { view } => { self.views.remove(&view);
                                            self.picked.remove(&view); self.wire(out); }
            Event::Action { view, id, fields } => match id.as_str() {
                "stop" | "start" | "restart" | "remove" => out.once(
                    format!("act:{}", fields.str("c")),
                    Spec::Http { method: Post, url: self.api(&format!("/containers/{}/{id}",
                                                                     fields.str("c"))), .. }),
                "shell" => out.once("shell", Spec::SessionCreate {
                    command: vec!["docker","exec","-it",&fields.str("c"),"sh"].into(),
                    cwd: project_root(), name: format!("docker:{}", fields.str("c")) }),
                "metric" => { self.picked.entry(view).or_default().toggle(fields.str("c"));
                              self.wire(out); }
                "logs" => { self.tailing.insert(fields.str("c")); self.wire(out); }
                _ => {}
            },
            Event::Reply { key, body } if key == "shell" => out.reveal(self.last_view, session(&body)),
            _ => {}
        }
        out.save(encode(self));
        for &v in &self.views { out.publish(v, self.render(v)); }
    }
}

// Всё состояние труб — одна функция «чего я хочу». Хост сам сверит с тем, что есть:
// закрыли последнюю панель — набор пуст — все потоки погасли. Сменили DOCKER_HOST —
// описания изменились — всё пересоздалось. Ни одной команды «погаси» руками.
impl Docker {
    fn wire(&self, out: &mut Out) {
        if self.views.is_empty() { return out.drop_all_matching("docker:*"); }
        out.ensure("docker:events", Spec::Http {
            url: format!("{}/v1.45/events", self.host), stream: true,
            framing: Framing::JsonLines, reconnect: Reconnect::Backoff { max_ms: 600_000 } });
        for c in &self.tailing {
            out.ensure(format!("docker:log:{c}"), Spec::Http {
                url: self.api(&format!("/containers/{c}/logs?follow=1&stdout=1&stderr=1")),
                stream: true, framing: Framing::DockerMux, reconnect: Reconnect::Backoff { .. } });
        }
        let picked: HashSet<&str> = self.picked.values().flatten().map(|s| &**s).collect();
        for c in picked {
            out.ensure(format!("docker:stat:{c}"), Spec::Http {
                url: self.api(&format!("/containers/{c}/stats?stream=1")), stream: true,
                framing: Framing::JsonLines, .. });
        }
        out.retain_only("docker:*", self.wanted_keys());   // остальное — погасить
    }
}
```

### Семь требований задачи 5, по пунктам

1. **Unix-сокет, `DOCKER_HOST`, контексты** — *выполнено* тем же добавлением
   схемы `unix:` в описание трубы (**добавление**, общее).
2. **Поток `/events` без опроса, переподключение с backoff** — *выполнено*,
   и backoff — поле `reconnect`, а не код: *лучше, чем в A*, где это девять
   строк с таймером в плагине.
3. **Действия и `docker exec -it` сессией** — *выполнено*, с оговоркой: ответ
   на создание сессии приходит письмом, `reveal` делается вторым шагом.
4. **Логи `follow=1` с мультиплексированным заголовком, 5000 строк** —
   *выполнено*; заголовок можно и не отдавать хосту, разбор восьми байт в
   `decode_mux` тривиален и не требует состояния между кадрами.
5. **Метрики графиком** — *с оговоркой, как в A*: нужен узел `sparkline`.
6. **Compose** — *выполнено*, труба `Process` с обрамлением `lines`.
7. **Три окна, per-view выбор, гашение при закрытии последней панели,
   переподключение при смене настройки** — *выполнено, и это самое красивое
   место модели*: всё это — одна функция `wire`, объявляющая «чего я хочу», и
   сверка у хоста. В A те же требования — четыре разных обработчика.

## B.5. Хост в B

Умеет всё то же, что в A (те же возможности всё равно нужны), **плюс**:

- **Реестр именованных труб** с описаниями, сверка желаемого с текущим,
  `ensure` / `replace` / `drop` / `retain_only`, шаблоны имён.
- **Политики живучести**: `restart`, `backoff`, `tries`, `linger_ms`,
  `reconnect`, `debounce_ms` — вместе с таймерами, счётчиками и журналом попыток.
- **Пачкование кадров** (коалесинг за 16 мс): без него поток логов в 10 тысяч
  строк в секунду даст 10 тысяч входов в гостя вместо шестидесяти.
- **Переживание перезагрузки кода плагина**: трубы остаются, новой инстанции
  выдаётся их список.
- **Хранилище состояния плагина** (`save`) и файловые команды, потому что
  прямого `std::fs` у гостя в строгом варианте нет (иначе появляется место,
  где он может заблокироваться).

**Минус, который надо назвать честно: B не экономит механику хоста.** Она
экономит **способы ошибиться**. Механики у хоста скорее больше, чем в A:
реестр, сверка и политики — это настоящий код, и его надо написать правильно
один раз, зато потом он правильный для всех плагинов сразу.

**Надзор — герметичный.** Вызов короткий по построению: нет импорта, который
ждёт. Дедлайн 50 мс на вызов, эпоха, дроп инстанции. Панель плагина **не
может** подвиснуть из-за автора, разве что он напишет счётный цикл — и тот
срубит эпоха. Это единственное место, где B строго сильнее A.

**Несколько окон и reconnect** — как в A: одна инстанция, представления
адресуются в событиях, снимок в командах, кэш снимков у хоста.

## B.6. Что B ломает и чем платит

Ломает то же, что A (`export handle/render` → `export update`; четыре срока
жизни → плагин и именованные трубы; владельцы эффектов не нужны — имя и есть
владелец), **но не ломает PL3**: «ни один импорт не ждёт» остаётся в силе —
просто теперь и импортов-то нет, есть возврат списка команд.

Чем платит, по-крупному:

1. **Линейный код превращается в машину состояний.** Каждая цепочка
   «сделай — дождись — сделай» стоит состояние плюс ветку. В задаче 1 это
   установка, в задаче 3 — запуск задачи, в задаче 2 — device flow (четыре
   состояния). Это ровно то, на что жаловался владелец, и B делает это хуже,
   а не лучше.
2. **«Принеси свою либу» умирает.** Чистые крейты (`serde_yaml`, `sha2`,
   парсер ANSI, парсер justfile) работают; всё, что хочет владеть соединением
   или `await` — `reqwest`, `tonic`, готовый клиент LSP — не работает никогда.
   Пункты 1 и 3 из списка владельца не выполняются.
3. **«Скачаем бинарник и запустим» — только через трубы хоста.** Что в наборе
   труб не предусмотрено, того плагин не сделает. Гибкость упирается в
   фантазию того, кто проектировал набор.
4. **Кадры стоят вызовов.** При 5–6 мкс на вход (замерено) и пачковании
   16 мс это не проблема до десятков тысяч кадров в секунду, но пачкование
   обязательно, а не по желанию.
5. **Счётная работа блокирует плагин целиком**: разбор большого `justfile`
   надо резать на куски руками, параллельности внутри плагина нет.
6. **Ни один известный мне зрелый плагинный рантайм так не устроен.** Elm и
   Redux — это архитектура *приложения*, а не граница доверия; из плагинных
   систем ближе всех декларативные языковые серверы Zed, но там это узкая
   подсистема, а не весь механизм. Это не довод «нельзя», это довод «мы будем
   первыми и узнаем цену сами».

## B.7. Что проверено в B

Отдельного спайка не делал. Из общего с A проверено: стоимость входа
(5–6 мкс на обмен, значит короткие вызовы дёшевы), эпоха, дроп инстанции,
стоимость инстанции. **Не проверял**: сверку именованных труб (это чистая
работа хоста, риска со стороны рантайма нет), переживание трубами перезагрузки
кода, пачкование.

## B.8. Сравнение B с тремя моделями

B проще **всех** — и трёх моделей, и A — по одной оси: у автора три понятия
(событие, команда, имя), одна функция, ноль ожиданий, и `update` **тестируется
обычным юнит-тестом без всякой инфраструктуры** — этого не даёт ни одна из
четырёх других моделей. По надзору B строго лучше всех: панель не может
подвиснуть.

B хуже всех по выразительности: она единственная, где нельзя написать
линейную цепочку и нельзя принести чужой крейт с собственным вводом-выводом.
По сравнению с моделью 1 она забирает у автора «рабочие инстанции» и не даёт
ничего взамен для долгой счётной работы.

---

# C. A и B рядом

| | A. Программа и почта | B. Трубы и редьюсер |
|---|---|---|
| что пишет автор | `fn main()` и цикл | одну функцию `update` |
| понятий у автора | письмо, цикл (+ актор, если нужен) | событие, команда, имя трубы |
| можно ли ждать | да, сколько угодно | негде и нечем |
| линейная цепочка «сделай — дождись — сделай» | три строки подряд | три состояния и три ветки |
| чужой крейт с собственным вводом-выводом | да | нет |
| панель может подвиснуть по вине автора | да (хост показывает «не отвечает») | **нет** |
| `update` тестируется юнит-тестом | не так прямо | **да, тривиально** |
| живучесть (backoff, linger, reconnect) | код плагина | **поле описания трубы** |
| переживает перезагрузку кода плагина | файлы на диске | **и файлы, и трубы, и процессы** |
| параллельность внутри плагина | да, актор = поток | нет |
| механики у хоста | меньше | **больше** (реестр, сверка, политики, пачкование) |
| способов ошибиться молча | больше | **меньше** |
| задача 2 (device flow) | цикл с `sleep` и опросом, 15 строк | четыре состояния |
| задача 5 (три окна, гашение потоков) | четыре обработчика | **одна функция `wire`** |

**И, что важно, они не конкуренты до конца: B выражается поверх A.** Цикл
`while let Ok(ev) = m.recv() { plugin.update(ev, &mut out); for c in out { m.send(c) } }` —
это тридцать строк SDK. Если механизмом сделать A, то B становится **формой,
которую SDK предлагает по умолчанию**, а цикл остаётся доступен тому, кому
нужен чужой крейт или линейная цепочка. Обратное неверно: выбрав B
механизмом, право ждать вернуть уже нельзя.

Именованные трубы и политики живучести из B — **отдельная хорошая идея,
которая работает и в A**. `spawn` с полями `restart: Backoff{tries}` и
`linger_ms` избавляет автора `lsp-diag` от тридцати строк кода в **любой**
модели. Это лучшее, что есть в B, и оно переносится.

---

# D. Что я ещё рассмотрел и отбросил

- **Плагин — клиент протокола демона по настоящему WebSocket изнутри wasm.**
  Взял из этого главное (плагин как равноправный клиент, один канал, протокол
  вместо десятка интерфейсов), но не буквальный сокет: WebSocket внутрь wasm
  тащит TLS, разбор кадров, зависимость от `wasi:sockets` и лишний слой в
  памяти демона, а даёт ровно то же, что импорт `recv`/`send` — только дороже
  на два порядка (замерено: письмо через импорт 5 мкс). Зато **форма
  сохраняется**: раз запросы и события — данные, тот же плагин однажды можно
  будет запустить отдельным процессом или на другой машине (D24, фаза 2),
  не меняя ни строчки у автора. Дверь открыта, входить сейчас не надо.
- **Только акторы, без главного плагина** (Lunatic, OTP как весь механизм).
  Красиво, но добавляет автору понятия (супервизор, стратегия перезапуска,
  адресация) ради того, что в molf нужно двум плагинам из пяти. Оставил
  акторов необязательным слоем A.
- **Скриптовый слой поверх wasm-ядра** (как плагины Obsidian на JS поверх
  нативного ядра). Это второй язык, второй набор прав, вторая модель
  безопасности и вторая история версий. Прямо противоречит D43 («один
  механизм») и принципу минимализма. Отбросил.
- **Плагин — обычный процесс ОС** (extension host в VS Code). Технически
  самое простое из всего и снимает вообще все вопросы про ожидание. Ломает D4
  и песочницу: мы теряем и лимит памяти, и контроль над файловой системой, и
  «один файл, который можно посмотреть, не запуская». Отбросил, но заметил:
  протокол из A — это ровно тот интерфейс, который понадобился бы, если бы
  однажды решили.
- **Все плагины в одной инстанции с общим циклом** (как модель 2 с одним
  потоком хоста): дешевле по памяти, но один счётный плагин морозит все.
  Отбросил в пользу «поток на плагин» — замерено, что это стоит 135 КБ.
- **Изоляты с событийным API** (Deno/Cloudflare Workers): их выбор «ничего
  не живёт между запросами» продиктован мультиарендностью, которой у нас нет.
  Взял у них только одно: событийный API поверх которого можно ничего не
  знать про потоки — это и есть B.

---

# E. Рекомендация

**Три модели пространство не покрывают.** Все три отвечают на вопрос «как
гость ждёт», оставив нетронутым вопрос «кто кого зовёт», — а именно из него
растёт большая часть механики, на которую жалуется владелец. Как только хост
перестаёт заходить в гостя, исчезают: нереентерабельность как проблема,
владельцы эффектов, четыре срока жизни, журнал эффектов, `settled`,
дедупликация, атомарность отмены, `LocalPool`, правило «`block_on` запрещён»,
рабочие инстанции как отдельный механизм и необходимость асинхронного хоста.
Это не оптимизация — это примерно половина спецификации плагинов.

**Рекомендую A («Программа и почта») как механизм и форму B как умолчание в
SDK.** Основания, по убыванию веса:

1. **Она отвечает на все четыре претензии владельца прямо, а не в обход.**
   Гибкость (полный WASI по декларации, чужие крейты, «скачать бинарник и
   запустить») — есть. Вес в сотни килобайт — не аргумент, и его нет. Плагин
   не мёртв между вызовами — он живёт всегда. Природа асинхронности — её
   больше нет: есть программа, которая ждёт письма.
2. **У хоста механики меньше, а не больше.** Ядро — тридцать строк
   синхронного кода. Это единственная модель из четырёх, которая **сохраняет
   A6** (демон без async-рантайма), и единственная, где убийство зависшего
   плагина стоит 0,1 мс без файберов и без дропа future.
3. **Надзор не хуже, а по числам лучше.** Убийство 131–173 мкс против 50 мс;
   эпоха работает при перевзводе дедлайна; уборка ресурсов — одно правило
   вместо системы владельцев; журнал того, куда ходит плагин, получается даром,
   потому что всё — типизированные данные; и есть рычаг, которого нет больше
   нигде: притормозить плагин, отдавая ему письма реже.
4. **Она скучная.** Синхронный вызов компонента и блокирующий импорт — самая
   проверенная временем часть wasmtime. Модель 3 стоит на «support is very
   incomplete» и открытых issue про таймауты.
5. **Так устроены все плагинные системы с богатым интерфейсом, которые
   работают** — VS Code, Obsidian, Raycast, OTP. Мы не первые.

**Чем платим и с чем надо согласиться заранее.** Автор может заморозить свою
панель — хост это покажет и даст убить, но запретить не сможет. Включённый
плагин всегда занимает поток и память. Перезагрузка кода плагина роняет его
процессы (в B — нет). И PL3/D38 придётся переписать, а не уточнить: «ни один
импорт не ждёт» заменяется на «ждёт ровно один импорт, и это единственное
место, где плагин ждёт».

**Если приоритет обратный** — «панель плагина не должна подвисать никогда,
даже по вине автора» важнее, чем «автор может написать что хочет», — тогда
правильный ответ B, и это осознанный отказ от пунктов 1 и 3 списка владельца.
Промежуточного варианта здесь нет: право ждать либо есть, либо его нет.

## Что проверить до того, как это станет решением

1. **Настоящий WIT-вариант**: собрать `request`/`event` как большие варианты
   с вложенными записями и померить обмен — сейчас мерил на строках.
   Ожидание из замера 64 КБ за 13 мкс: копирование не узкое место.
2. **`wasi:http` живым крейтом в синхронном хосте** (`wstd` или `waki`) —
   и заодно посчитать, что реально стоит тащить tokio внутрь демона ради
   «принеси свою либу». Может оказаться, что `wasi:http` надо давать не всем,
   а по декларации и с предупреждением.
3. **`std::net` из гостя** под `wasi:sockets` в синхронном линкере — это то,
   чего владелец хотел в пункте 1, и это ни разу не проверено.
4. **Сквозной прогон одной из пяти задач** на спайке с двумя окнами: панель,
   долгоживущий процесс, reconnect, убийство. Ровно тот сценарий, который в
   спеке значится первой проверкой достаточности модели.
5. **Порог сторожа** «не читал почту N секунд»: подобрать так, чтобы честно
   занятый плагин не получал ярлык «не отвечает».

## Приложение: замеры

`scratchpad/free-spike/measurements.txt`. wasmtime 48.0.1, wit-bindgen 0.51,
`wasm32-wasip2`, синхронный хост (`add_to_linker_sync`, `Command::instantiate`,
`wasi_cli_run().call_run`), поток на инстанцию, эпоха 20 мс/тик с перевзводом
дедлайна при возврате из импорта.

```
T6  инстанция + первый обмен            1,44 мс
T1  обмен письмами                      5,3–6,1 мкс
T1d обмен кадром 256 Б / 4 КБ / 64 КБ   5,3 / 7,3 / 13,3 мкс  (до 4,9 ГБ/с)
T1b std::fs изнутри живого цикла        работает
T2  убийство в припаркованном recv      173 мкс
T3  убийство в 30-секундном импорте     131 мкс
T4  эпоха рубит счётную петлю           490 мс при бюджете 500 мс
T4b простой 2 с (100 тиков) и письмо    жив, отвечает
T5  4 инстанции × 20 000 обменов        139 мс (одна: 122 мс) — параллельно
T7  32 инстанции: подъём/память/уборка  2,06 мс / +4,3 МБ / 1,64 мс
```
