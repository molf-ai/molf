# Контракт плагина

Это WIT-контракт между демоном molf и wasm-плагином, каким он получился после
разбора пяти спорных мест (`reports/decision-*.md`). Здесь только контракт;
почему он такой, в [`design.md`](design.md); как это выглядит у автора, в
[`sdk.md`](sdk.md). Эскиз, не собранный WIT: имена и формы точные, детали
записей могут уточниться на спайках.

## Правила, из которых выведена форма

1. **Плагин ждёт, хост в плагин не заходит.** У плагина нет экспортов, кроме
   `wasi:cli/run`. Всё общение через письма: хост кладёт событие в ящик,
   плагин забирает его через `wait`. Замерено: письмо 5–13 мкс, снятие
   зависшего в `wait` 131–173 мкс, без async-рантайма в хосте.
2. **Один интерфейс меняется с одной скоростью.** Спайк `vspike3`: новая
   функция в существующем интерфейсе и новый интерфейс не ломают старых
   плагинов; новое поле записи или случай варианта ломают. Поэтому контракт
   разбит по типам, которые интерфейс называет, а не по подсистемам. Ни
   `ext(list<u8>)`, ни зарезервированных случаев нет: новое событие это
   новое имя канала и новая функция `take-*`, новая возможность это новая
   функция или новый интерфейс, несовместимое изменение это новая версия
   одного маленького интерфейса рядом со старой.
3. **Список импортов компонента это версия и права.** Хост читает
   `component_type().imports()` до инстанцирования, сверяет с таблицей
   поддерживаемых версий и показывает человеку, какие возможности плагин
   просит. Отказ в праве это реализация, возвращающая `denied`, а не
   отсутствие интерфейса.
4. **Ресурс это запрос плюс события.** Ни один импорт не ждёт внешнего
   мира, кроме `wait`, `wait-for` и `flush`. Кадры процессов, прогресс,
   изменения файлов, тики приходят письмами.
5. **Потоки байт в гостя не заходят.** Вывод процесса, хвост сессии, лог
   плагина живут в каналах журнала у хоста; панель ссылается на канал.

## Каналы и письма

```wit
package molf:plugin@0.1.0;

/// Заморожен. Ничто здесь не меняет формы: новое уезжает в новые функции
/// и новые интерфейсы.
interface core {
    /// Письмо: в каком канале лежит событие и его номер в канале.
    record delivery { channel: u32, seq: u64 }
    variant closed { shutdown, killed, host-gone }

    /// Рукопожатие. Плагин перечисляет каналы, которые знает его SDK, по
    /// имени ("core", "view", "proc", "proc.frames", "download", "watch",
    /// "timer", "sessions", "config"); хост отвечает номерами, `none` там,
    /// где канала нет или право не выдано. Новый вид события это новое имя.
    open: func(channels: list<string>) -> list<option<u32>>;

    /// Верх цикла: плагину нечем заняться. Сбрасывает часы готовности.
    /// Единственное место покоя; эпоха перевзводится при возврате отсюда.
    wait: func() -> result<delivery, closed>;
    /// Внутри блокирующего вызова: плагин ждёт ответа на запрос `seq`.
    /// Часы готовности не сбрасывает; хост показывает человеку, какого
    /// запроса ждёт плагин. Возвращает письма, пришедшие раньше ответа;
    /// SDK откладывает их в свою очередь.
    wait-for: func(seq: u64) -> result<delivery, closed>;
    /// Обратное давление: блокирует, пока исходящая очередь полна.
    flush: func();
    /// Отказаться от запроса; поздний ответ хост отбросит по `seq`.
    cancel: func(seq: u64);
    /// Хост мягко прервал долгий вызов человеком: очередной `wait-for`
    /// вернёт `interrupted`. Плагин, игнорирующий это, снимается трапом.

    record start-info {
        plugin-id: string, plugin-version: string, generation: u64,
        cold: bool,                       // демон только что запустился
        data-dir: string, cache-dir: string, state-dir: string,
        platform-os: string, platform-arch: string,
        /// Ресурсы с метками, пережившие прошлое поколение, и что хост
        /// с ними сделал (см. `resources.live`).
        resources: list<live-resource>,
        last-error: option<string>,
    }
    record live-resource { id: u64, kind: string, tag: string, label: string,
                           since-ms: u64, state: adopted }
    enum adopted { alive, restarted, killed, lost }
    record busy-input { dropped: u32, since-ms: u64 }
    record reply { seq: u64, ok: bool, payload: list<u8> }

    /// channel "core"
    take-event: func() -> option<core-event>;
    variant core-event {
        started(start-info),
        shutdown,
        interrupted(u64),                 // человек прервал вызов `seq`
        input-while-busy(busy-input),     // сколько ввода выброшено за заморозку
        reply(reply),                     // ответ на запрос: payload по типу запроса
        job-done(job-result),
        log-level(level),
    }
    record job-result { job: u64, ok: bool, payload: list<u8>, elapsed-ms: u64 }
    enum level { error, warn, info, debug, trace }

    /// Работа во второй инстанции того же плагина: обычная блокирующая
    /// функция, которая может ждать сколько угодно, не трогая панель.
    job-spawn: func(role: string, args: list<u8>) -> result<u64, error>;
    job-cancel: func(job: u64);

    variant error { denied(string), limit(u32), invalid(string), io(string) }
}
```

Полосы. У ящика две полосы: `high` для ввода человека, ответов и системных
событий, `low` для кадров процессов, прогресса и тиков. `wait` отдаёт письма
из `high` первыми. Когда плагин не входил в `wait` дольше 1 с, хост перестаёт
класть ввод в ящик и отдаёт его потом одним `input-while-busy`.

Ввод несёт `age-ms` и `context-revision`: плагин, разбирающий очередь после
заморозки, видит, что событию 12 секунд и контекст сменился.

## Представление и оболочка

```wit
/// Медленный: не называет ни одного типа словаря интерфейса.
interface shell {
    type view-id = u64;
    enum notice-tone { info, warn, error }
    /// Кому адресовано: окну представления или клиенту, из которого пришла
    /// команда палитры без панели (`origin` в `view.command`).
    variant target { view(view-id), origin(u64), all }
    notify: func(t: target, tone: notice-tone, text: message);
    reveal-session: func(t: target, session: u64) -> result<_, error>;
    /// Открыть файл на строке тем, чем открывает сам molf (`$EDITOR` сессией
    /// с повторным использованием); плагин о редакторе не знает.
    open-path: func(t: target, path: string, line: option<u32>) -> result<_, error>;
    /// Только `http`, `https`, `mailto`; остальное `denied`.
    open-url: func(url: string) -> result<_, error>;
    /// Какие команды манифеста сейчас имеют смысл (палитра гасит остальные);
    /// `all` для команд без контекста окна.
    commands-enabled: func(t: target, ids: list<string>);
}

/// Быстрый: события представления и публикация. Меняется вместе со
/// словарём, поэтому словарь вынесен в `molf:ui/*` по архетипам.
interface view {
    type view-id = u64;
    record context { project-root: option<string>, worktree: option<string>,
                     cwd: option<string>, session: option<u64>,
                     repo: option<string>, revision: u64 }
    record opened { view: view-id, window-key: string, context: context,
                    visible: bool, cols: u32, rows: u32 }
    record input { view: view-id, age-ms: u32, context-revision: u64 }
    /// `rows` всегда содержит строку под курсором, когда выделения нет.
    record action { input: input, part: string, id: string, rows: list<string> }
    /// Часть и есть форма; `row` есть, если форму открыли со строки.
    record submit { input: input, part: string, row: option<string>,
                    fields: list<tuple<string, string>> }
    record stdin { input: input, part: string, text: string }
    /// Команда с `context = "view"` приходит как `action` с пустыми `rows`.
    /// С `context = "session"` или `"none"` — сюда: `context` захвачен в
    /// момент нажатия (сессия, cwd, проект), `origin` — клиент, куда
    /// отвечать через `shell.target::origin`. «Активной сессии» как цели
    /// эффекта по-прежнему нет (D40): цель названа в письме.
    record command { id: string, origin: u64, context: option<context>,
                     age-ms: u32 }
    record render-requested { view: view-id, seq: u64 }

    /// channel "view"
    take-event: func() -> option<view-event>;
    variant view-event {
        opened(opened), closed(view-id), context(opened), visible(tuple<view-id, bool>),
        render-requested(render-requested),
        action(action), submit(submit), stdin(stdin),
        command(command),                                // команда манифеста без окна
        selection(tuple<input, string, list<string>>),   // part, keys
        expansion(tuple<input, string, string, bool>),   // part, row key, open: раскрыли или схлопнули
        query(tuple<input, string, string>),             // part, текст живого запроса (search = ask)
        more(tuple<input, string>),                      // part: человек дошёл до конца окна строк
        moved(tuple<input, string, string, option<string>>), // part, key, before
    }
    /// Вырезано после ревизии примеров: field-changed, filter, sort, tab,
    /// viewport — ни одна из пяти задач не подписалась. Новый вид события
    /// это новая функция take-*, старых плагинов не ломает.

    /// Модель изменилась: хост сам решит, когда и для каких представлений
    /// спросить снимок (видимое не чаще 30/с, скрытое 1/с, закрытое никогда).
    dirty: func(view: view-id);
    dirty-all: func();
    /// Начало ответа на `render-requested`: далее публикации частей из
    /// `molf:ui/*`, затем `commit`. Хост применяет всё разом.
    begin: func(view: view-id, seq: u64);
    set-root: func(view: view-id, part: string);
    drop-part: func(view: view-id, part: string);
    commit: func(view: view-id, seq: u64);
}
```

Хост меряет `render-requested → commit` по `seq`. Если ответа нет 500 мс,
представление помечается устаревшим визуально, а в карточке плагина
появляется запись. Различать «занят» и «забыл ответить» не нужно, это одно
число, и оно видно.

### Роли: эскиз, не проверен

Контракты из `docs/vision.md` (провайдер транскрипции, обработчик ссылок,
тип вкладки) в ящике не экспорт, а письмо с ответом: хост в гостя не
заходит. Роли объявляются в манифесте, потому что из списка импортов
компонента их не прочесть.

```wit
/// Медленный. Одна форма на все роли: полезная нагрузка по схеме роли,
/// дедлайн у хоста, «не ответил» это исход, а не исключение.
interface roles {
    record request { id: u64, role: string, payload: list<u8>, deadline-ms: u32 }
    /// channel "roles", полоса high
    take-request: func() -> option<request>;
    answer: func(id: u64, payload: list<u8>);
    decline: func(id: u64, reason: string);
}
```

Роль, которой нужен мгновенный ответ (чья это ссылка), вопросом не
решается: плагин объявляет шаблоны в манифесте, хост выбирает сам и уже
выбранному кладёт `request`. Проверить на самой требовательной к задержке
роли до заморозки `shell`.

## Словарь интерфейса: архетипы

Интерфейс на архетип. Плагин импортирует только те, что использует. Часть
это архетип с данными; композиция ссылается на части по id. Дерева нет.
Строки диффятся по ключу в SDK, на провод идут патчи. Полная форма в
`reports/decision-ui.md`; здесь сигнатуры.

```wit
package molf:ui@0.1.0;

interface types {
    type view-id = u64;
    type part-id = string;
    /// Строка для человека: ключ каталога плагина и именованные аргументы.
    /// Переводит хост; локаль, склонение и «3 минуты назад» его.
    variant arg { text(string), int(s64), real(f64), bytes(u64),
                  moment(s64), span(s64), key(string) }
    record message { key: string, args: list<tuple<string, arg>> }
    /// Данные, которые не переводятся: путь, ветка, текст диагностики.
    variant label { msg(message), data(string) }
    enum tone { normal, dim, accent, success, warning, danger }
    enum unit { count, bytes, percent, millis, per-second }
    type icon = string;
    record progress { done: u64, total: option<u64>, unit: unit }
}

interface actions {
    use types.{message, icon};
    enum shape { press, toggle, confirm, form, link, copy }
    flags places { part, row, empty }
    record action { id: string, title: message, shape: shape,
                    form: option<string>, question: option<message>, on: option<bool>,
                    href: option<string>, key: option<string>,
                    /// Для `copy` на части: текст; на строке берётся `row.copy`.
                    copy: option<string>,
                    danger: bool, enabled: bool, at: places }   // умолчание at = part
}

interface rows {
    use types.{label, icon, tone, part-id, progress, message};
    record cell { text: option<label>, icon: option<icon>, tone: tone,
                  real: option<f64>, moment: option<s64>, span: option<s64>,
                  bytes: option<u64> }
    record row { key: string, parent: option<string>, lazy: bool,
                 cells: list<cell>, tone: tone,
                 facets: list<tuple<string, string>>,
                 actions: list<string>, detail: option<part-id>,
                 copy: option<string> }                        // текст для `shape::copy` на строке
    variant patch { reset(list<row>), upsert(list<row>), drop(list<string>), clear }
    enum select { none, single, multi }
    record facet { id: string, title: message, values: list<tuple<string, message>> }
    record empty-state { title: message, body: option<message> }   // кнопки: action.at::empty
    flags notify { selection, expansion, more }
    /// `host` — фильтрует хост по тому, что уже прислано; `ask` — текст
    /// запроса уходит плагину (`view-event::query`, дебаунс 150 мс у хоста,
    /// только последний), а часть показывает «ищу», пока не придёт `commit`.
    enum search { none, host, ask }
}

interface list {
    use types.{view-id, part-id, message};
    use actions.{action};
    use rows.{patch, select, facet, empty-state, notify, search};
    record spec { title: option<message>, actions: list<action>, facets: list<facet>,
                  search: search, select: select, reorder: bool, notify: notify,
                  empty: option<empty-state> }
    publish: func(view: view-id, part: part-id, spec: spec, rows: patch);
}

interface table {
    use types.{view-id, part-id, message};
    use actions.{action};
    use rows.{patch, select, facet, empty-state, notify, search};
    enum format { text, number, bytes, moment, span, chip, icon, percent }
    record column { id: string, title: message, format: format,
                    width: option<u32>, sortable: bool }
    record spec { columns: list<column>, sort: option<tuple<string, bool>>,
                  actions: list<action>, facets: list<facet>, search: search,
                  select: select, notify: notify, empty: option<empty-state> }
    publish: func(view: view-id, part: part-id, spec: spec, rows: patch);
}

/// Кольцо строк живёт у хоста (канал журнала). В снимке только ссылка.
interface log {
    use types.{view-id, part-id, message};
    use actions.{action};
    variant source { channel(u64), file(tuple<string, u32>) }   // канал, или файл с хвостом в N строк
    record spec { source: source, follow: bool, search: bool, wrap: bool,
                  actions: list<action>, stdin: bool }            // stdin: поле ввода → view-event::stdin
    publish: func(view: view-id, part: part-id, spec: spec);
}

interface chart {
    use types.{view-id, part-id, message, unit};
    resource series {
        constructor(title: message, unit: unit, window-ms: option<u64>, points: u32);
        id: func() -> u64;
        push: func(moment: s64, value: f64);     // окно и прореживание у хоста
        clear: func();
    }
    enum shape { line, area, bars }
    /// Окно и прореживание объявлены у серии; часть только рисует.
    record spec { shape: shape, series: list<u64>, title: option<message> }
    publish: func(view: view-id, part: part-id, spec: spec);
}

interface form {
    use types.{view-id, part-id, message};
    record choice { value: string, title: message }
    record num { min: option<f64>, max: option<f64>, step: option<f64>, int: bool }
    variant kind { line, multiline(u32), secret, number(num), toggle,
                   select(list<choice>), multiselect(list<choice>), path(bool), span }
    /// Живой формы нет: `field-changed` вырезан, зависимость полей —
    /// фаза 2; ошибку после отправки возвращает `reject`, черновик уцелевает.
    record field { id: string, title: message, help: option<message>,
                   required: bool, kind: kind, value: option<string>,
                   placeholder: option<message>, error: option<message> }
    record spec { title: option<message>, fields: list<field>, submit: message,
                  cancel: option<message> }
    publish: func(view: view-id, part: part-id, spec: spec);
    /// Ответ на submit, если валидации хоста мало; черновик сохраняется.
    reject: func(view: view-id, part: part-id, errors: list<tuple<string, message>>);
}

interface detail {
    use types.{view-id, part-id, message, label, tone};
    use actions.{action};
    record pair { title: message, value: label, copy: bool }
    record spec { title: option<label>, subtitle: option<label>, pairs: list<pair>,
                  body: option<part-id>, actions: list<action> }
    publish: func(view: view-id, part: part-id, spec: spec);
}

interface tabs {
    use types.{view-id, part-id, message, icon};
    record tab { id: string, title: message, count: option<u32>, part: part-id, closable: bool }
    publish: func(view: view-id, part: part-id, tabs: list<tab>, default: option<string>);
}

interface split {
    use types.{view-id, part-id};
    enum axis { row, column }
    publish: func(view: view-id, part: part-id, axis: axis,
                  parts: list<part-id>, ratio: list<f32>);
}

/// Люк: стилизованные строки без раскладки. Панель из люка помечена
/// в карточке плагина как raw text.
interface text {
    use types.{view-id, part-id, label, tone};
    use actions.{action};
    enum role { body, mono }
    record run { text: label, tone: tone, role: role, strong: bool }
    record line { runs: list<run>, indent: u8, key: option<string>, actions: list<string> }
    publish: func(view: view-id, part: part-id, lines: list<line>,
                  actions: list<action>, wrap: bool);
}

interface status {
    use types.{view-id, message, icon, tone};
    use actions.{action};
    /// Кнопка полосы состояния это запись действия: у неё есть подпись и ключ.
    record item { id: string, icon: option<icon>, text: option<message>,
                  tone: tone, action: option<action> }
    /// Полоса состояния принадлежит плагину, не представлению: плагин без
    /// панели тоже имеет строку. Показывает каждый клиент по своим настройкам.
    publish: func(items: list<item>);
}

interface notices {
    use types.{view-id, message, label, tone, progress};
    use actions.{action};
    /// `body` это label: баннер показывает текст чужой ошибки, не строку каталога.
    /// Кнопки это записи действий, а не идентификаторы: у кнопки есть подпись.
    record notice { id: string, tone: tone, title: message, body: option<label>,
                    progress: option<progress>, actions: list<action>, dismissible: bool }
    /// `none` — баннеры плагина у каждого клиента (плагин без панели);
    /// `some(view)` — баннеры этого представления.
    publish: func(view: option<view-id>, notices: list<notice>);
}
```

Подтверждение это состояние хоста: `shape = confirm` разворачивается на месте
действия, событие уходит плагину только после подтверждения. Формы
валидирует хост по типу поля до захода в плагин; `reject` для того, чего
хост знать не может. Поле `secret` никогда не попадает в снимок.

## Ресурсы

```wit
package molf:host@0.1.0;

interface common {
    variant owner { view(u64), plugin }
    /// `secret(key)` подставляет значение из `secrets` при `exec`; в аудит
    /// и журнал попадает `<secret:key>`, значение — никогда.
    variant arg { text(string), secret(string) }
    record command { program: string, args: list<arg>, cwd: option<string>,
                     env: list<tuple<string, arg>>, env-inherit: bool }
    /// `json-docs` — многострочные документы подряд (`kubectl -o json -w`).
    enum framing { raw, lines, content-length, json-lines, json-docs }
    enum overflow { stall, drop-oldest }
    enum on-adopt { keep, restart, kill }
    enum signal { hup, int, term, kill, usr1, usr2, stop, cont }
    variant error { denied(string), limit(u32), tag-taken(u64),
                    no-such(u64), invalid(string), io(string) }
}

interface proc {
    use common.{owner, command, framing, overflow, on-adopt, signal, error};
    /// Куда идёт stdout/stderr. В канал журнала процесса вывод идёт всегда;
    /// `frames` дополнительно отдаёт кадры плагину, `file` пишет в файл.
    variant sink { journal, frames(framing), file(tuple<string, u64>) }   // путь, потолок байт
    record spawn-spec { cmd: command, stdin: bool, out: sink, err: sink,
                        overflow: overflow, group: bool,
                        tag: option<string>, on-adopt: on-adopt,
                        ring-lines: option<u32>,        // потолок кольца канала процесса
                        label: string }
    /// `sensitive`: вывод отдаётся плагину, а в канал журнала идёт только
    /// `<redacted N bytes>` — для `op read`, `aws sts` и прочих, чей вывод
    /// и есть секрет; дальше плагин кладёт его в `secrets.set`.
    record run-spec { cmd: command, stdin: option<list<u8>>, timeout-ms: option<u32>,
                      once: option<string>, label: string, sensitive: bool }
    record completion { id: u64, code: option<s32>, signal: option<signal>,
                        stdout: list<u8>, stderr: list<u8>, truncated: bool,
                        cancelled: bool, timed-out: bool, replayed: bool }

    spawn: func(o: owner, s: spawn-spec) -> result<u64, error>;
    write: func(p: u64, bytes: list<u8>) -> result<u32, error>;    // принято байт
    close-stdin: func(p: u64) -> result<_, error>;
    signal-proc: func(p: u64, s: signal, group: bool) -> result<_, error>;
    channel-of: func(p: u64) -> u64;                                 // канал журнала процесса
    by-tag: func(tag: string) -> option<u64>;                        // усыновлённый по метке
    run: func(o: owner, s: run-spec) -> result<u64, error>;
    lookup-once: func(key: string) -> option<completion>;

    /// channel "proc"
    take-event: func() -> option<proc-event>;
    variant proc-event {
        spawned(tuple<u64, u32>),                       // id, pid (не `started`: то у плагина)
        exited(exited), writable(u64), lagged(tuple<u64, bool, u32>),
        run-done(completion),
    }
    record exited { id: u64, code: option<s32>, signal: option<signal>,
                    cancelled: bool, reason: string }
    /// channel "proc.frames" — отдельный канал в полосе low
    take-frames: func() -> option<frames>;
    record frames { id: u64, stderr: bool, seq: u64, frames: list<list<u8>> }
}

interface download {
    use common.{owner, error};
    enum unpack { none, gzip, tar-gz, tar-zst, zip }
    record spec { url: string, dest: string, unpack: unpack, sha256: option<string>,
                  executable: bool, resume: bool, tag: option<string>, label: string }
    start: func(o: owner, s: spec) -> result<u64, error>;
    cancel: func(d: u64) -> result<_, error>;
    /// channel "download" (полоса low, не чаще 4 Гц)
    take-event: func() -> option<download-event>;
    variant download-event { progress(progress), done(done) }
    record progress { id: u64, done: u64, total: option<u64> }
    record done { id: u64, path: string, sha256: string, bytes: u64,
                  cancelled: bool, error: option<string> }
}

interface watch {
    use common.{owner, error};
    record spec { root: string, include: list<string>, exclude: list<string>,
                  debounce-ms: u32, default-excludes: bool, tag: option<string> }
    start: func(o: owner, s: spec) -> result<u64, error>;
    stop: func(w: u64) -> result<_, error>;
    /// channel "watch"
    take-event: func() -> option<watch-event>;
    enum change { created, modified, removed }
    variant watch-event { batch(batch), degraded(tuple<u64, string>) }
    record batch { id: u64, changes: list<tuple<string, change>>, dropped: u32 }
}

interface timer {
    use common.{error};
    after: func(ms: u32, tag: string) -> result<u64, error>;
    every: func(ms: u32, tag: string) -> result<u64, error>;    // тики схлопываются
    cancel: func(t: u64) -> result<_, error>;
    /// channel "timer"
    take-event: func() -> option<tick>;
    record tick { id: u64, tag: string, skipped: u32 }
}

interface sessions {
    use common.{owner, command, signal, error};
    record create-spec { cmd: command, name: option<string>,
                         tags: list<tuple<string, string>>, reuse-tag: option<string> }
    record info { id: u64, name: string, cwd: string, alive: bool,
                  by-plugin: bool, tags: list<tuple<string, string>>,
                  pid: option<u32>, foreground: option<string> }   // pid shell'а, имя переднего процесса
    create: func(o: owner, s: create-spec) -> result<u64, error>;
    list: func(tags: list<tuple<string, string>>, mine: bool) -> list<info>;
    send-text: func(o: owner, s: u64, text: string, submit: bool) -> result<_, error>;
    send-signal: func(o: owner, s: u64, sig: signal) -> result<_, error>;
    close: func(o: owner, s: u64, force: bool) -> result<_, error>;
    rename: func(o: owner, s: u64, name: string) -> result<_, error>;
    /// Хвост экрана как канал журнала (потолок частоты у хоста).
    tail-channel: func(s: u64, lines: u32) -> result<u64, error>;
    /// channel "sessions": только сессии, созданные этим плагином.
    take-event: func() -> option<session-event>;
    enum agent-state { started, waiting, done }
    enum agent-source { hooks, heuristic }
    variant session-event {
        agent(agent), closed(u64),
    }
    record agent { session: u64, state: agent-state, source: agent-source, at-ms: u64 }
}

/// Наблюдение за всеми сессиями, отдельный импорт и отдельная строка в
/// карточке плагина. Тот, кто только создаёт свои сессии, этот интерфейс не
/// импортирует и чужих событий не видит: импорт `sessions` читается как
/// «управляет своими», импорт `agents` как «слушает всех».
interface agents {
    use common.{error};
    use sessions.{info, agent};
    list: func() -> list<info>;
    info: func(s: u64) -> result<info, error>;
    /// channel "agents"
    take-event: func() -> option<agent>;
}

interface journal {
    use common.{error};
    enum level { error, warn, info, debug, trace }
    /// Собственный канал плагина с именем: `plugin:<id>/<name>`.
    open: func(name: string, cap-lines: u32) -> result<u64, error>;
    /// Никогда не ждёт и не отказывает: сверх бюджета хост роняет и считает.
    write: func(channel: u64, lvl: level, target: string, message: string,
                fields: list<tuple<string, string>>);
    enabled: func(lvl: level) -> bool;         // SDK зеркалит в log::max_level
}

interface secrets {
    use common.{error};
    get: func(key: string) -> option<string>;
    set: func(key: string, value: string) -> result<_, error>;
}

interface config {
    now-ms: func() -> s64;                       // часы хоста: снимок и сравнения по ним
    get-string: func(path: string) -> option<string>;
    get-bool: func(path: string) -> option<bool>;
    get-int: func(path: string) -> option<s64>;
    get-float: func(path: string) -> option<f64>;
    get-string-list: func(path: string) -> option<list<string>>;
    /// channel "config": секция плагина изменилась
    take-event: func() -> option<string>;
}

interface net {
    use common.{owner, error};
    /// Разовый HTTP-запрос с телом целиком, как операция (D44).
    /// Для потокового тела и «своей библиотеки» плагин импортирует
    /// `wasi:http/outgoing-handler` напрямую: TLS и allowlist у хоста.
    record request { method: string, url: string, headers: list<tuple<string, string>>,
                     body: option<list<u8>>, timeout-ms: u32, follow-redirects: u8 }
    record response { id: u64, status: u16, headers: list<tuple<string, string>>,
                      body: list<u8>, truncated: bool }
    start: func(o: owner, r: request) -> result<u64, error>;
    cancel: func(r: u64);
    /// channel "net"
    take-event: func() -> option<net-event>;
    variant net-event { done(response), failed(tuple<u64, string>) }
}

world plugin {
    import molf:plugin/core;
    import molf:plugin/shell;
    import molf:plugin/view;
    import molf:ui/list;      // и другие архетипы по потребности
    import molf:host/proc;    // и другие ресурсы по потребности; `agents` только у наблюдателей
    import wasi:cli/environment@0.2.0;   // std
    import wasi:random/random@0.2.0;     // PKCE, `state`, джиттер backoff
    import wasi:filesystem/types@0.2.0;  // preopen папок плагина
    export wasi:cli/run@0.2.0;           // точка входа: fn main()
}
```

## Что хост делает без просьбы

- Каждый процесс получает канал журнала `plugin:<id>/proc:<label>#<n>`;
  вывод в него идёт всегда, даже когда плагин читает кадры. Дренаж труб у
  хоста, процесс на полной трубе не встанет.
- Секреты из `secrets.get` и известные форматы токенов вырезаются из всех
  каналов плагина на входе в хранилище.
- Каждый хостовый вызов с эффектом пишется в канал плагина записью
  `kind = audit`: программа и аргументы, хост и путь запроса без query,
  созданная сессия. Пишется всегда, не зависит от уровня.
- Помеченный ресурс переживает поколение по объявленному `on-adopt`;
  бесхозный (метку не назвали 10 с) гасится с записью в журнал.
- Занятая метка возвращает `tag-taken(id)`: «этот rust-analyzer уже живёт».
- Превышение лимита возвращает `limit(retry-after-ms)`, зажигает метку на
  панели и пишет строку в журнал. Бюджеты живут на плагине, не на поколении.

## Что проверить спайком до заморозки

1. Часы готовности на трёх случаях: вязкий плагин, долгий `wait-for`,
   бесконечный цикл; пороги 300 мс, 1 с, 10 с.
2. Обратное давление по вводу: два «Approve» за долгий вызов дают один.
3. Версия интерфейса рядом со старой на настоящем `molf:ui/list`.
4. Хендл ресурса внутри записи и размер `flags` в Canonical ABI.
5. Стена строк: 10 000 строк в хранилище хоста, 200 изменений в секунду,
   три представления; поток 5000 строк/с в кольцо с фильтром.
6. Сток WASI stdout, который не давит обратно и не трапает.
