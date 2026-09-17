# Покрытие API: плагины терминального мира

Пятнадцать популярных плагинов и инструментов из мира терминалов (Zellij,
tmux, Neovim, Raycast, Warp, Zed) положены на API из `sdk.md`, `protocol.md`
и `design.md` с одной целью: найти дыры, а не подтвердить форму. Список
возможностей каждого взят с его README или документации (ссылки внизу), не
по памяти. Для каждого: что делает, как ложится на наш API по пунктам,
чего не хватает с именованными дырами, вердикт.

Правила, о которые эти плагины ударяются чаще всего, названы заранее,
чтобы ниже на них ссылаться, а не переписывать:

- **R5 «потоки байт в гостя не заходят»** (`protocol.md`, правило 5): вывод
  сессии есть только как канал журнала для `ui.log()`; кадры плагин
  получает только от процессов, которые сам породил через `spawn`.
- **D40 «никакой активной сессии»** (`docs/spec/plugins.md`, PL27): сессия
  приходит плагину только как захваченный контекст представления
  (`Context::session()`) или команды манифеста с `context = "session"`.
- **W «раскладка только у окна»** (`docs/spec/windowing.md`): демон и
  плагин не знают вкладок и панелей; `reveal_session` это просьба, и она
  адресуется через `cx.view(v)`.
- **T6 «буфер обмена у окна»** (`docs/spec/terminal.md`): копирование и
  вставка это действия окна; в контракте плагина буфера обмена нет вовсе.
- **PL4 «WASI только файлы»** с preopen каталогов плагина и `dirs`
  манифеста: домашний каталог, `/proc`, `~/.ssh` гостю не открыты.
- **Вырезано после ревизии** (`protocol.md`): `filter`, `sort`, `tab`,
  `viewport`, `field-changed`, `reveal-view`, `replay-frames`. Поиск
  `search` у списка и таблицы это фильтр хоста по подстроке над уже
  опубликованными строками; в плагин текст запроса не приходит.
- **PL20 «модальное окно плагина»** — фаза 2. Панель плагина живёт в доке,
  всплывающего пикера над терминалом нет.

---

## 1. Zellij strider и session-manager

### Что делает

strider (по `default-plugins/strider/src/main.rs`):
- дерево каталога хоста: `scan_host_folder`, обновление по `FileSystemUpdate`;
- стрелки, `Enter`/`Tab`/`→` вход в каталог, `←` наверх, `Esc` сброс;
- живой поиск: каждый набранный символ меняет фильтр, отдельный
  `search_view`;
- открытие файла в редакторной панели Zellij (`open_file`), «закрыть себя
  после выбора» (`close_on_selection`, `hide_self`), `caller_cwd`;
- режим filepicker: другой плагин зовёт strider через pipe и получает путь
  назад (`PipeMessage`, `block_cli_pipe_input`);
- `show_hidden_files`, мышь (клик, колесо, наведение).

session-manager (по `zellij.dev/documentation/session-resurrection`):
- список живых и завершённых сессий, `Tab` переключает вкладки, фильтр по
  имени;
- attach к живой, «воскресить» завершённую из сериализованной раскладки
  (панели, вкладки, команды в панелях, порядок вкладок; по желанию viewport
  и N строк scrollback);
- при воскрешении команды не запускаются, а показывают «Press ENTER to
  run…»; `--force-run-commands` для CLI;
- удаление сессий из кеша, новая сессия с раскладкой, переименование.

### На нашем API

- **Дерево каталога** — `ui.list(Part::Tree)` со строками `row(path).parent(dir).lazy()`
  для каталогов; `ViewEvent::Expand { row }` → `cx.job(read_dir, path).then(..)`
  досылает детей `upsert`-патчем. Скан идёт через `std::fs::read_dir` в
  `job`: корень проекта открыт по `dirs = ["projects"]`. Обновления —
  `cx.watch(root).debounce(ms(300))` → `WatchEvent::Changed` → пересобрать
  затронутые узлы. Раскрытие хранит хост, второй скан после reconnect не
  нужен.
- **Навигация клавишами** — у хоста: список умеет стрелки, `Enter` это
  `act(Act::Open).key("enter").at(ROW)`.
- **Живой поиск** — `.search()` у списка: хост фильтрует по подстроке
  опубликованные строки. Работает ровно настолько, насколько дерево
  опубликовано целиком; ленивые дети под фильтр не попадают, а публикация
  всего дерева упирается в потолок строк («показано 10 000 из 24 318»).
- **Открыть файл** — редактора нет. `cx.sessions().send_text(ctx.session(), &format!("{editor} {path}")).submit()`
  в сессию контекста представления (приём `lsp-diag`), либо
  `cx.shell().open_url(format!("file://{path}"))`.
- **Терминал здесь** — `cx.sessions().create(cmd(shell).cwd(dir)).start()`;
  показать его — `cx.view(view).reveal_session(s)`.
- **Скрытые файлы** — `#[derive(Settings)] struct Cfg { show_hidden: bool }`,
  `HostEvent::Config`.
- **Список сессий** — `cx.agents().list()` (импорт `agents`, строка в
  карточке «слушает всех»): `info.name`, `cwd`, `alive`, `tags`.
  Показать — `reveal_session` из панели. Убить — `cx.sessions().close(s)`
  только для своих.

```rust
ViewEvent::Expand { part: Part::Tree, row } => {
    cx.job(read_dir, PathBuf::from(&row)).tag(Work::Scan(row.clone())).then(|this, _cx, kids| {
        this.tree.insert(row, kids?);          // children keyed by full path
        Ok(())                                  // dirty on its own; patch = upsert of kids
    });
}
ViewEvent::Action { view, id: Act::Open, rows, .. } => {
    let Some(sid) = cx.views().get(view).and_then(|c| c.session()) else { return Ok(()) };
    cx.sessions().send_text(sid, &format!("{} {}", self.cfg.editor, rows[0])).submit()?;
}
```

Если `job` со сканом висит (NFS, 200 000 файлов): панель жива, строка
остаётся `lazy` без детей, хост ничего не показывает сам, автор обязан
поставить `ui.notice("scan", Tone::Info, m!(scanning))` по состоянию.
В карточке плагина работа видна как ресурс.

### Чего не хватает

- **G-query-input.** Поиск по всему дереву (strider ищет глубже
  раскрытого). (а) Нужен текст запроса в плагине, чтобы искать по
  неопубликованному. (б) Обход: форма с полем `line` и `submit` — поиск по
  `Enter`, не по букве; либо `ui.log().input()` → `ViewEvent::Stdin` —
  тоже по `Enter`. (в) Вырезанное событие `filter`.
- **G-editor.** Открыть файл. (а) Редактор. (б) `$EDITOR` в сессию
  контекста — работает, но требует сессии в контексте. (в) Граница molf:
  редактора нет.
- **G-layout.** `hide_self`, `close_on_selection`, новая сессия с
  раскладкой, панель как всплывающий пикер над терминалом (в Zellij strider
  открывают плавающей панелью). (а) Закрыть свою панель, открыть панели по
  раскладке. (б) Нет. (в) Граница W и PL20 (фаза 2).
- **G-cli-pipe.** Режим filepicker: другой плагин или CLI зовёт strider и
  получает путь. (а) Сообщение плагину извне и ответ. (б) Файл в каталоге
  данных плюс `cx.watch` — уродливо и без ответа. (в) Отсутствующий ресурс
  хоста (Zellij pipes).
- **G-foreign-session-control.** Убить чужую сессию из session-manager.
  (а) `close` на сессии, которую плагин не создавал. (б) `run(kill pid)` —
  pid сессии плагину не известен. (в) Отсутствующее право (`sessions:kill`),
  спорное намеренно.
- **G-session-restore.** Список завершённых сессий и воскрешение из
  раскладки. (а) Каталог умерших сессий с их командами и раскладкой. (б)
  Плагин может вести свой каталог только для сессий, которые сам создал.
  (в) Отсутствующий ресурс + граница W.
- **G-session-info.** Переименовать сессию. (а) `sessions.rename`. (б) Нет.
  (в) Отсутствующая функция, дешёвая.

### Вердикт

**В основном** для strider (дерево, вотчер, поиск по опубликованному,
терминал здесь — ложатся; глубокий поиск и «открыть файл» через обход),
**частично** для session-manager: список и переход есть, но управление
чужими сессиями, воскрешение и раскладка — за границей, а переключение
сессий уже есть в ядре (`SwitchSession`, P20).

---

## 2. zjstatus

### Что делает

(по README `dj95/zjstatus`)
- полоса состояния с тремя зонами `format_left/center/right`, шаблоны с
  цветами;
- виджеты: `mode` (режим Zellij), `tabs` (с индикаторами fullscreen, sync,
  floating, активная/неактивная), `datetime` (формат, таймзона), `session`,
  `command` (внешняя команда по интервалу, `static`/`dynamic`
  рендеринг, парсинг вывода как формата), `notifications` (по pipe с
  таймаутом), `swap_layout`, `pipe` (внешние данные по pipe);
- клик мышью по вкладке — переход, по виджету — действие;
- `hide_frame_for_single_pane`, рамка панели, `zjframes`.

### На нашем API

- **Зоны и шаблоны** — `ui.status([status::item(id).icon(i).text(m).tone(t).action(..)])`:
  плоский список элементов, без зон и без цветов из шаблона (цвет это
  `tone`). Порядок элементов = порядок в списке.
- **`datetime`** — `cx.timer().every(ms(1000), Alarm::Clock)` → dirty →
  `status::item("clock").text(m!(clock, at = cx.now()))` с `arg::moment`;
  формат абсолютного времени в контракте не назван (хост переводит
  `moment`, но описано только относительное «3 минуты назад»).
- **`command`** — `cx.timer().every(interval, Alarm::Cmd(i))` →
  `cx.process().run(cmd(..)).then(|this, _, out| this.widgets[i] = out?.stdout_text())`.
  При интервале 1 с это 60 запусков в минуту на виджет: пример лимита в
  `design.md` — «ограничен: спавнов 30/мин».
- **`session`** — имя сессии из `cx.views().get(v).session()` и
  `cx.agents().info(s).name`: нужен импорт `agents`, иначе только id.
- **`mode`** — у molf режимов нет, не нужно.
- **`tabs`, `swap_layout`, клик по вкладке** — вкладок плагин не видит и не
  переключает.
- **`notifications`, `pipe`** — сообщения снаружи в плагин нет.
- **Полоса без панели** — `design.md` обещает «элемент полосы состояния это
  `ui.status`» плагину без панели, но `status.publish(view, items)`
  адресован представлению, а представления у такого плагина нет.

```rust
Event::Timer(Alarm::Cmd(i)) => {
    let w = &self.cfg.commands[i];
    cx.process().run(cmd(&w.program).args(&w.args)).timeout(ms(2_000))
        .then(move |this, _cx, out| { this.out[i] = out?.stdout_text().trim().to_owned(); Ok(()) });
}
fn render(&self, _v: &View, ui: &mut Ui) {
    ui.status(self.out.iter().enumerate()
        .map(|(i, t)| status::item(Widget::Cmd(i)).text(d!(t))));   // no zones, tone instead of colour
}
```

Зависшая команда виджета: `run` с `timeout` вернёт `TimedOut`, текст
виджета остаётся старым, автор красит его `Tone::Dim`. Хост сам ничего не
подписывает: `then` не считается ожиданием.

### Чего не хватает

- **G-layout.** Виджет `tabs` и переход по клику, `swap_layout`. (а)
  Список вкладок окна и `activate_tab`. (б) Нет. (в) Граница W.
- **G-cli-pipe.** `notifications` и `pipe`: `zellij pipe -n zjstatus ...`
  из скрипта. (а) `molf plugin send <id> <text>` → `HostEvent::Message`.
  (б) Файл + вотчер. (в) Отсутствующий ресурс хоста.
- **G-spawn-budget.** Виджет с интервалом 1 с. (а) Периодический запуск без
  штрафа лимита и без аудит-строки на каждый запуск. (б) Долгий процесс
  (`while sleep 1; do ..; done` в `sh -c`) с `Framing::Lines` — один
  спавн. (в) Лимит хоста; предложение — `run(..).every(span, tag)` во
  владении хоста.
- **G-status-without-view.** Кому публикуется полоса плагина без панели.
  (а) Адрес публикации «все окна». (б) Нет. (в) Неясность контракта.
- **G-moment-format.** Часы. (а) Абсолютный формат `moment` («14:03»).
  (б) `d!(format!(..))` из `cx.now()` — тогда локаль и часовой пояс
  считает плагин. (в) Недоговорённость в `types.arg`.

### Вердикт

**Частично**: `datetime`, `command`, `session` и цвета-тона ложатся; всё,
что про вкладки и раскладку, и всё, что приходит по pipe, — нет.

---

## 3. tmux-resurrect / tmux-continuum

### Что делает

(по README обоих)
- сохраняет и восстанавливает все сессии, окна, панели и их порядок,
  точные раскладки панелей (даже в zoom), cwd каждой панели, активную и
  альтернативную сессию/окно, активную панель, сгруппированные сессии;
- восстанавливает запущенные программы из консервативного списка (`vi vim
  nvim emacs man less more tail top htop irssi weechat mutt`), список
  расширяем;
- по желанию: содержимое панелей (scrollback capture), сессии vim/neovim,
  окружение оболочки;
- `prefix + C-s` / `prefix + C-r`, хуки на save/restore, каталог сохранений;
- continuum: автосохранение каждые 15 мин, авто-restore при старте сервера,
  автозапуск tmux при загрузке системы, индикатор в полосе состояния,
  несколько серверов.

### На нашем API

- **Список живых сессий с cwd** — `cx.agents().list()` даёт `id, name, cwd,
  alive, by-plugin, tags` для всех сессий; этого хватает на «какие сессии
  в каких каталогах».
- **Что в них запущено** — в `info` нет foreground-программы; демон это
  знает (интеграция с оболочкой T17, OSC 133), но плагину не отдаёт.
- **Расписание** — `cx.timer().every(mins(15), Alarm::Save)` → снимок в
  `cx.store().set("snapshot", &snap)` (атомарно, хост).
- **Восстановление** — на `HostEvent::Started { cold: true }` или по
  кнопке: для каждой записи `cx.sessions().create(cmd(shell).cwd(cwd)).tag("resurrect", key).reuse().start()`,
  затем `send_text(s, program)` **без** `submit` — ровно UX Zellij «нажмите
  Enter, чтобы запустить». `reuse()` не плодит дубли при повторном
  restore.
- **Раскладка** — недоступна ни на чтение, ни на запись. Демон, впрочем,
  сам восстанавливает сессии со снимком экрана после рестарта (ST, DM),
  так что половина задачи в ядре.
- **Scrollback capture** — плагин не читает вывод сессии.
- **Индикатор** — `ui.status([item("last-save").text(m!(saved, at = t))])`.

```rust
Event::Timer(Alarm::Save) => {
    let snap: Vec<Saved> = cx.agents().list().into_iter().filter(|i| i.alive)
        .map(|i| Saved { name: i.name, cwd: i.cwd, program: self.guess(&i) }).collect(); // guess: none
    cx.store().set("snapshot", &snap)?;
}
Event::Host(HostEvent::Started { cold: true, .. }) => for s in cx.store().get::<Vec<Saved>>("snapshot")? {
    let h = cx.sessions().create(cmd(&self.cfg.shell).cwd(&s.cwd)).tag("resurrect", &s.name).reuse().start()?;
    if let Some(p) = s.program { cx.sessions().send_text(h, &p)?; }   // no submit: person presses Enter
}
```

### Чего не хватает

- **G-layout.** Окна, панели, порядок, zoom, активная панель. (а) Чтение и
  запись раскладки. (б) Нет. (в) Граница W: раскладка у окна в
  `windows.json`, демон её не видит.
- **G-session-info.** Foreground-программа и pid сессии. (а) Поле
  `info.foreground: option<string>` (демон знает по OSC 133 или по
  `tcgetpgrp`). (б) Никакого: `ps` по pid нельзя, pid тоже неизвестен.
  (в) Отсутствующее поле.
- **G-session-output.** Сохранить содержимое экрана и scrollback. (а)
  Снимок текста сессии в файл или строкой. (б) Нет. (в) Граница R5; но
  демон сам пишет снимок `GHOSTSNP`, так что «функция экспорта снимка в
  текст» была бы дешёвой.
- **G-session-restore.** Восстановление на «чужие» сессии: сессии, которые
  плагин создаёт, помечены `by-plugin` и получают имя «с подписью
  плагина»; настоящая сессия человека не воссоздаётся как его. (а)
  Создать сессию от имени человека. (б) Жить с подписью. (в) Правило
  именования P5–P6, спорное.

### Вердикт

**Частично**: расписание, каталоги и «предложить команду, не запуская»
ложатся хорошо, но именно то, чем resurrect отличается от восстановления
самого демона — раскладка, программы, содержимое — за границами.

---

## 4. telescope / fzf

### Что делает

(по README обоих)
- telescope: пикеры `find_files`, `git_files`, `live_grep`, `grep_string`,
  `buffers`, `oldfiles`, `git_commits/bcommits/branches/status/stash`,
  `lsp_*`, `diagnostics`, `commands`, `keymaps`, `help_tags`, `marks`,
  `quickfix`;
- живой промпт: результат обновляется на каждую букву; сортировщики
  (fuzzy, fzy, Levenshtein) ранжируют;
- превью: файл с подсветкой, git diff, quickfix;
- мультивыбор `Tab`/`S-Tab`; действия: открыть, в split, во вкладке, в
  quickfix; свои маппинги; стратегии раскладки (dropdown, cursor, ivy);
- fzf: расширенный синтаксис (`'exact`, `^prefix`, `!inverse`, `|`),
  `--preview cmd`, `--bind key:action` (`execute`, `reload`,
  `change-preview`, `become`), потоковый ввод из команды, `--height`,
  `--popup` в tmux/Zellij, интеграция с оболочкой `CTRL-T`, `CTRL-R`,
  `ALT-C`, `**<TAB>`.

### На нашем API

- **`find_files`** — `cx.process().run(cmd("fd").cwd(root)).then(..)` →
  `ui.list(Part::Files).search().select(Select::Multi)`: до потолка строк
  хост фильтрует по подстроке сам, ранжирования нет, порядок = порядок
  публикации. Репозиторий на 100 000 файлов упирается в потолок с
  пометкой «показано 10 000 из …», и дальше нужен запрос в плагин.
- **`live_grep`** — по определению запрос идёт в `rg`; текста запроса
  плагин не получает. Обход: `ui.log(Part::Grep).channel(ch).input("q")` →
  `ViewEvent::Stdin { text }` по `Enter` → `cx.process().run(cmd("rg").args(["--json", &text]))`
  → строки списка. Не «живой», а «по Enter».
- **Ранжирование** — хост знает подстроку; нечёткий скор с приоритетом
  по имени файла — только в госте, а гость не видит запроса.
- **Превью** — `row(key).detail(Part::Preview)` + `ui.log(Part::Preview).from_file(path).tail(n)`
  для строки под курсором. Курсор плагину не приходит: только
  `Notify::SELECTION` (выделение, не курсор), и строка в `rows` действия.
  Публиковать `detail` для каждой из 10 000 строк — 10 000 открытых файлов у
  хоста; для выделенной — круг «выделил → событие → render» на каждое
  движение. Подсветки синтаксиса нет: `log` читает файл как хвост, `text`
  — люк.
- **Мультивыбор и действия** — `Select::Multi`, `act(Act::Open).key("enter").at(ROW)`,
  в `rows` приходит весь выбор. «Открыть» = `$EDITOR path` в сессию
  контекста; «в split» — раскладка не наша; quickfix — нечего.
- **`buffers`** — буферов нет; ближайшее — сессии: `cx.agents().list()`.
- **`git_commits`, `git_branches`** — `run(git log --format=…)` → список;
  превью diff — `run(git show)` → `ui.text` mono.
- **`--reload`, `execute`, `become`** — действия с `then`; `become` (заменить
  пикер программой) = `sessions().create(cmd)`.
- **`--popup`, стратегии раскладки** — панель в доке, модального нет
  (PL20).
- **`CTRL-R` история оболочки** — файл истории в `~` не открыт (PL4), а
  вставить выбранное в строку ввода = `send_text` без `submit` в сессию
  контекста.

```rust
ViewEvent::Stdin { part: Part::Grep, text } => {          // Enter, not per keystroke
    cx.cancel_tag(Work::Grep);
    cx.process().run(cmd("rg").args(["--json", "--max-count", "200", &text]).cwd(&self.root))
        .timeout(ms(10_000)).tag(Work::Grep)
        .then(|this, _cx, out| { this.hits = parse_rg(&out?.stdout); Ok(()) });
}
fn render(&self, view: &View, ui: &mut Ui) {
    let cur = view.selection(Part::Hits).first();           // selection, not cursor
    ui.list(Part::Hits).search().select(Select::Multi).notify(Notify::SELECTION)
        .rows(self.hits.iter().map(|h| row(&h.key).title(d!(&h.line)).subtitle(d!(&h.file))
            .detail(cur.filter(|c| *c == &h.key).map(|_| Part::Preview))));
    if let Some(h) = cur.and_then(|c| self.hit(c)) { ui.log(Part::Preview).from_file(&h.file).tail(80); }
}
```

Если `rg` завис (сетевой диск): `then` молчит, старые строки на месте,
хост не показывает ничего; `timeout(10 s)` даёт `TimedOut` в баннер по
правилу 3. Панель отзывчива всё время.

### Чего не хватает

- **G-query-input.** Живой промпт. (а) Событие «текст запроса изменился» с
  дебаунсом хоста и состоянием «ищу» у части, плюс порядок строк как
  ранжирование. (б) `Stdin` по `Enter` или форма — работает, но это другой
  инструмент: пикер без живого поиска не пикер. (в) Вырезанное событие
  `filter`.
- **G-cursor-preview.** Превью строки под курсором с подсветкой. (а)
  `Notify::CURSOR` (с дебаунсом) и просмотрщик файла/диффа как архетип или
  как `source` у `log` с подсветкой. (б) `detail` по выделению — один
  лишний клик и полный круг на каждую строку; без подсветки. (в)
  Отсутствующее событие + отсутствующий архетип.
- **G-layout.** Всплывающий пикер над терминалом, `--popup`, dropdown. (а)
  Модальная или плавающая панель. (б) Панель в доке. (в) PL20, фаза 2.
- **G-editor.** «Открыть в буфере», split, quickfix. (в) Граница molf.
- **G-focus.** Пикер, вызванный командой палитры без панели, должен знать,
  в какую сессию вставлять `CTRL-T`/`CTRL-R`. (а) Контекст команды с
  сессией в `HostEvent::Command`. (б) Только через открытую панель. (в)
  Дыра SDK: спека знает `context = "session"` (K11), SDK — нет.

### Вердикт

**Частично**: списки, мультивыбор, действия и `fd`/`rg`-источники
ложатся; живой запрос, ранжирование и превью — сердце пикера — не
выражаются без обходов, которые меняют инструмент.

---

## 5. lazygit

### Что делает

(по README)
- стейджинг файлов, отдельных ханков и строк в окне стейджинга;
- коммит, amend старого коммита, интерактивный ребейз (squash, fixup,
  drop, edit, reword, перестановка), cherry-pick, custom patch из коммита;
- ветки: создать, checkout, удалить, rebase, merge; worktrees; git flow;
- стеши; граф коммитов с раскраской по автору; сравнение двух коммитов;
- фильтр `/` в каждом окне; bisect; сабмодули; undo/redo по reflog;
- custom commands (свои сочетания клавиш и шаблоны команд), custom pagers,
  custom diff renderers.

### На нашем API

- **Панели** — `ui.split(Part::Root, Axis::Row).parts([(Part::Left, 0.4), (Part::Right, 0.6)])`;
  слева `ui.tabs(Part::Left, [files, branches, commits, stash])`, справа
  просмотр.
- **Файлы и стейджинг файлов** — `run(git status --porcelain=v2)` →
  `ui.list(Part::Files)` с `act(Act::Stage).key("space").at(ROW)` →
  `run(git add -- path)`. Обновление: `cx.watch(wt).include(["**"])`
  плюс перечитывание после каждой своей команды.
- **Ханки и строки** — диффа как архетипа нет. `run(git diff -- path)` →
  `ui.text(Part::Diff).lines(diff.lines().map(|l| line().key(l.id).mono(d!(l.text)).tone(t).actions([Act::StageLine])))`:
  у строки люка есть `key` и `actions`, значит «stage this line» это
  действие на строке; ханк — действие на строке заголовка `@@`. Плагин
  собирает патч сам и применяет `git apply --cached` (так делает и
  lazygit). Выделить диапазон строк нельзя: у `text` нет `select`.
- **Коммит, reword** — `act(Act::Commit).form(Part::CommitForm)` →
  `ViewEvent::Submit { fields }` → `run(git commit -m)`. Amend — `--amend --no-edit`.
- **Интерактивный ребейз** — `ui.list(Part::Rebase).reorder()`: `Moved`
  переставляет, действия `Squash/Fixup/Drop/Edit` меняют глагол строки;
  «выполнить» пишет todo-файл сам и запускает
  `run(git rebase -i base).env("GIT_SEQUENCE_EDITOR", "true")` с
  `once(Once::Rebase(base))`. Конфликт → список конфликтных файлов →
  `$EDITOR file` в сессию контекста.
- **Ветки, стеши, cherry-pick, bisect, reflog undo** — списки + `run`,
  разрушающие с `.confirm(..)` и `once`.
- **Граф** — `run(git log --graph --format=…)` → `ui.text` mono: символы
  графа это данные; строка коммита с действиями. Раскраска по автору —
  `tone`, шести тонов на авторов не хватит.
- **Фильтр `/`** — `.search()` у списков; в `text` поиска нет.
- **Custom commands** — `#[derive(Settings)]` с шаблонами, форма из
  плейсхолдеров, `run`. Custom pagers/diff renderers — нет: `text` рисует
  что дали, `delta` можно прогнать процессом и показать в `ui.log()` —
  тогда без действий на строках.
- **Ядро уже содержит панель Source Control** (D18, PL21): половина этого
  плагина дублирует ядро, и «нет по умолчанию» из CLAUDE.md здесь
  срабатывает первым.

```rust
ViewEvent::Action { id: Act::StageLine, part: Part::Diff, rows, .. } => {
    let patch = self.diff.patch_for_lines(&rows)?;        // one-line patch, headers rebuilt
    cx.process().run(cmd("git").args(["apply", "--cached", "--unidiff-zero", "-"]).cwd(&self.wt))
        .stdin(patch).once(Once::Stage(self.rev, rows[0].clone())).then(|this, cx, out| { out?.check()?; this.refresh(cx) });
}
```

Зависший `git` (lock, hook): `run` без `timeout` висит в `then`, панель
жива, кнопка «stage» второй раз — второй `git`; автор ставит `timeout` и
блокирует действие `.enabled(!self.busy)`.

### Чего не хватает

- **G-diff-view.** Дифф с выделением строк/ханков, подсветкой, переносом,
  поиском. (а) Архетип `diff` (или `text` с `select` и `search`). (б) Люк
  `text` с действиями на строках — работает построчно, без диапазонов,
  панель помечена raw text. (в) Отсутствующий архетип.
- **G-cursor-preview.** Дифф коммита под курсором в правой половине. (б)
  По выделению с круговым запросом. (в) См. §4.
- **G-editor.** Разрешение конфликтов, редактирование сообщения коммита в
  редакторе. (б) `$EDITOR` в сессию. (в) Граница molf.

### Вердикт

**В основном**: почти всё это команды `git` со списками и формами, и на
API ложится; построчный стейджинг и граф живут в люке, диапазонов нет.
Отдельный вопрос владельцу: ядро уже несёт Source Control.

---

## 6. harpoon

### Что делает

(по README ветки `harpoon2`)
- пометить файл (`list:add()`), перейти по номеру (`list:select(n)`),
  `prev()`/`next()`;
- быстрое меню: редактируемый список, перестановка, удаление;
- списки на проект: ключ — cwd или ветка git (`get_root_dir`, `key`);
- свои списки: терминалы, tmux-команды, произвольные действия с `add`,
  `select`, `encode`, `decode`;
- интеграция с telescope; `save_on_toggle`, `sync_on_ui_close`; открыть в
  split/вкладке через расширения.

### На нашем API

- **Пометки** — в molf «место» это не позиция в файле, а сессия или
  каталог. Список `Vec<Mark { kind: Session(id) | Dir(path) | Cmd(line) }>`
  в `cx.store().set(key_for(project, branch), ..)`; ключ — `project_root()`
  из контекста плюс ветка из `run(git rev-parse --abbrev-ref HEAD)`.
- **Меню** — `ui.list(Part::Marks).reorder().select(Select::Single)
  .actions([act(Act::Jump).key("enter").at(ROW), act(Act::Remove).key("d").at(ROW)])`;
  `ViewEvent::Moved { key, before }` переставляет.
- **Переход по номеру** — команды манифеста `slot-1..9` с `key`:
  `HostEvent::Command(Act::Slot(n))`. Сессия — `cx.view(v).reveal_session(id)`,
  но `v` есть только у панели: без открытой панели показать сессию
  некуда. Каталог — `sessions().create(cmd(shell).cwd(dir)).tag("harpoon", dir).reuse()`
  → тот же вопрос «показать где».
- **Свои списки** — тип `Mark` растёт вариантами; `Cmd(line)` = `send_text(..).submit()`.
- **Пометка файла** — редактора нет; `File(path)` ⇒ `$EDITOR path` в
  сессию.

```rust
Event::Host(HostEvent::Command(Act::Slot(n))) => match self.marks.get(n - 1) {
    Some(Mark::Session(s)) => {
        // Nowhere to reveal: `reveal_session` needs a view, and a hot key has none.
        let Some((v, _)) = cx.views().iter().next() else { return Err(Error::invalid("open the panel first")) };
        cx.view(v).reveal_session(*s)?;
    }
    Some(Mark::Cmd(line)) => { /* which session? none in a context-free command */ }
    _ => {}
}
```

### Чего не хватает

- **G-focus.** Горячая клавиша без панели: показать сессию, вставить
  команду. (а) У `HostEvent::Command` контекст (окно-источник, сессия под
  фокусом) и адресат для `reveal_session`/`send_text` без `ViewId`. В
  спеке это есть: `PluginCommand` с `origin`, `window.reveal-session(owner, ..)`
  (PL27), `context = "session"` (K11); в SDK потерялось. (б) Держать
  панель открытой. (в) Дыра SDK, не граница.
- **G-editor.** Пометки в файлах. (в) Граница molf.
- **G-layout.** Открыть в split. (в) Граница W.

### Вердикт

**В основном**: для сессий и каталогов harpoon это тридцать строк, и
меню ложится один в один; ломается только «по клавише без панели», и это
дыра SDK, которую спека уже закрыла.

---

## 7. nvim-dap + nvim-dap-ui

### Что делает

(по README обоих)
- адаптеры: `executable` (stdio), `server` (TCP), `pipe`; конфигурации
  запуска/attach;
- брейкпоинты: условные, по счётчику, logpoints, exception breakpoints;
- шаги: over/into/out, reverse, continue back, run to cursor, restart
  frame, goto; terminate/disconnect;
- REPL с вычислением выражений; hover; переменные с раскрытием; потоки и
  стек; интегрированный терминал для отлаживаемой программы
  (`runInTerminal`);
- dap-ui: элементы scopes (правка значений, отправка в REPL), stacks
  (переход к кадру), watches, breakpoints (toggle), repl, console;
  плавающие элементы; раскладки; панель управления play/step.

### На нашем API

- **Адаптер stdio** — как `lsp-diag`:
  `cx.process().spawn(cmd(adapter)).stdin().stdout(Framing::ContentLength).stderr(Sink::Journal).group().tag(Res::Dap(session)).on_adopt(OnAdopt::Kill)`
  (сессия отладки не переживёт поколение честно). DAP это JSON-RPC-подобный
  конверт с `seq`/`request_seq` — `molf::jsonrpc` не подходит буквально,
  разбор свой; корреляция запрос↔ответ и таймауты — своя карта
  `pending: HashMap<u64, Pending>` плюс `cx.timer().after(.., Alarm::Timeout(seq))`.
- **Адаптер TCP** — сокетов нет; обход — мост процессом (`socat - TCP:…`
  или адаптер в stdio-режиме, если умеет).
- **Брейкпоинты** — редактора нет: форма «файл, строка, условие» и
  `ui.list(Part::Bps)` с `act(Act::Toggle).on(bp.enabled)`. Exception
  breakpoints — фасет/тоглы.
- **Шаги** — действия части `act(Act::StepOver).key("f10")` и т. д. в
  контексте `PluginPanel`; `.enabled(self.stopped)`.
- **Переменные** — `ui.list(Part::Vars)` с `row(var_ref).lazy()`; `Expand`
  → `variables(variablesReference)` → `upsert` детей. Правка значения —
  `act(Act::Set).form(Part::SetForm).at(ROW)` → `setVariable`.
- **Стек и потоки** — `ui.list(Part::Stack)` с `parent = thread`;
  `Notify::SELECTION` → `scopes(frameId)` для выбранного кадра.
- **Watches** — форма + список, пересчёт при каждом `stopped`.
- **REPL** — `let ch = cx.journal().open("repl", 2000)?;`
  `ui.log(Part::Repl).channel(ch).input("expr")` → `ViewEvent::Stdin` →
  `evaluate` → результат `cx.journal().write(ch, ..)`.
- **Console** — события `output` адаптера → тот же или второй канал; при
  `runInTerminal` (обратный запрос от адаптера) —
  `cx.sessions().create(cmd(args).cwd(cwd).env(..))` и ответ
  `{ shellProcessId }` — pid у сессии не выдаётся, ответить нечем (поле
  необязательное, многие адаптеры переживут).
- **Где остановились** — источник показать нельзя; заменитель — `ui.text`
  с ±20 строками файла (корень проекта открыт по `dirs`) и `tone` на
  текущей строке.
- **Плавающие элементы, раскладки** — `split`/`tabs` внутри панели, не
  плавающие.

```rust
fn request(&mut self, cx: &mut Cx<Self>, cmd: &str, args: Value, k: Pending) -> Result<()> {
    let seq = self.next_seq(); self.pending.insert(seq, k);
    self.dap.write(&dap::request(seq, cmd, args))?;               // Content-Length by SDK
    cx.timer().after(ms(5_000), Alarm::Timeout(seq));             // adapter hung → banner, not a hang
    Ok(())
}
Event::Proc { proc, event: ProcEvent::Frame(f) } => match dap::parse(f.bytes())? {
    Msg::Response { request_seq, body, .. } => self.settle(request_seq, body, cx)?,
    Msg::Event { event: "stopped", body } => { self.stopped = true; self.refresh_frames(cx)? }
    Msg::Request { seq, command: "runInTerminal", args } => self.run_in_terminal(seq, args, cx)?,
    _ => {}
}
```

Зависший адаптер: кадры перестают приходить, `Alarm::Timeout(seq)` даёт
баннер «adapter did not answer», кнопка «Restart» = `signal(Term)` +
новый `spawn`. Хост сам подписывает только замороженный **плагин**, не
молчащий процесс.

### Чего не хватает

- **G-editor.** Брейкпоинты в тексте, «перейти к кадру», hover. (б)
  Форма «файл:строка» и `text`-заглушка — работает, но это отладчик без
  редактора. (в) Граница molf.
- **G-sockets.** Адаптеры `server`/TCP (debugpy attach, delve). (б) Мост
  процессом. (в) Граница (нет `wasi:sockets`), обход честный.
- **G-session-info.** `shellProcessId` для `runInTerminal`. (а) pid у
  `sessions.create`/`info`. (б) Не отвечать. (в) Отсутствующее поле.
- **G-rpc-correlate.** Корреляция запрос→ответ с таймаутом для протоколов
  по stdio (LSP, DAP, MCP — у всех одно и то же). (а) В SDK:
  `proc.request(msg).timeout(span).then(..)`. (б) Своя карта + таймер —
  двадцать строк на плагин, и `lsp-diag` их уже написал. (в) Удобство SDK,
  не контракт.

### Вердикт

**Частично**: протокольная половина (процесс, кадры, деревья переменных,
стек, REPL как лог с полем) ложится хорошо; половина, привязанная к
исходному тексту, — за границей «нет редактора».

---

## 8. asciinema

### Что делает

(по README)
- `rec`: запись сессии терминала в файл, по желанию с вводом клавиатуры,
  переменными окружения, заголовком, командой, лимитом простоя;
- `play`: скорость, лимит простоя, пауза, шаги, циклы; маркеры по ходу;
- `stream`: живая трансляция локально (встроенный HTTP-сервер) и на
  сервер; одновременно запись и трансляция;
- формат asciicast v3 (заголовок: размер терминала, тема, команда,
  заголовок; события с временем и типом), zstd, конвертация v1/v2/v3 → raw
  или текст, конкатенация;
- `upload`/`auth` на asciinema.org; headless-режим и exit status для CI.

### На нашем API

- **Записать текущую сессию** — вывод сессии в госте недоступен (R5): у
  `sessions` есть только `tail_channel(s, n)` для `ui.log`, и только для
  своих сессий; ввода нет вовсе (T4: клавиши идут в движок).
- **Записать новую сессию** — обёртка:
  `cx.sessions().create(cmd("asciinema").args(["rec", &path, "--title", &t])).tag("rec", &id).start()`.
  Запись живёт в процессе asciinema внутри сессии, плагин ей не касается.
  Это честный способ, и им же живут все, кто ставит asciinema поверх чужого
  терминала.
- **Список записей, play** — файлы в `cx.paths().data` → `ui.table`;
  `play` = `sessions().create(cmd("asciinema").args(["play", &path]))`.
- **Upload** — `run(asciinema upload path)` процессом; `cx.net().post` с
  телом из памяти гостя для файла в десятки мегабайт — плохая идея, а
  multipart в `net` не описан.
- **Stream** — `spawn(asciinema stream --local)` с `Framing::Lines` и
  меткой; URL из вывода → `ui.detail` с `.copy()` и `open_url`.
- **Тайминг, размер терминала, тема** — всё внутри asciinema.

### Чего не хватает

- **G-session-output.** Запись существующей сессии и «сохранить последние
  N минут». (а) Кадры вывода сессии плагину, хотя бы для сессий, которые
  человек явно выбрал (действие с контекстом сессии — согласие есть). (б)
  Только обёртка новой сессии. (в) Граница R5 намеренная; вопрос
  владельцу — не сделать ли исключение «по явному выбору человека».
- **G-session-input.** Запись нажатий. (в) Граница T4.
- **G-focus.** «Начать запись» из палитры для сессии под фокусом. (в) См.
  §6.

### Вердикт

**Частично**: плагин-лаунчер (запись новых сессий, каталог, upload, play,
stream) — полностью; запись того, что уже на экране, — нет, и это
намеренно.

---

## 9. Raycast Clipboard History и Snippets

### Что делает

(по руководству Raycast)
- история: захват текста, картинок, файлов, ссылок, e-mail, цветов;
  поиск; фильтр по типу; pin; переименование; «Paste as…» с форматами;
  `Enter` вставляет в активное приложение, `⌘↵` копирует; исключённые
  приложения; хранение до N месяцев; «Paste Sequentially»; Ask Clipboard;
- сниппеты: текст с именем и ключевым словом; ключевое слово раскрывается
  при наборе в любом приложении по границе слова; плейсхолдеры
  `{clipboard}`, `{date:fmt}`, `{cursor}`, `{uuid}`, `{argument}`,
  `{selection}`; поиск и вставка в активное приложение; теги;
  импорт/экспорт JSON, из TextExpander/Espanso; общие сниппеты команды.

### На нашем API

- **Захват буфера обмена** — в контракте нет ни чтения, ни записи, ни
  наблюдения. Буфер обмена по T6 принадлежит окну, демон может быть на
  другой машине.
- **Вставить в активное приложение** — в molf «активное приложение» это
  сессия под фокусом: `send_text(ctx.session(), text)` без `submit` из
  панели. Из палитры — G-focus.
- **Копировать** — единственная копирующая вещь в контракте:
  `detail.pair.copy = true` — хост копирует значение пары по клику. Для
  сниппетов это подходит: `ui.detail(Part::Snip).pair(m!(body), d!(text)).copy()`.
- **Сниппеты: хранение, поиск, теги** — `cx.store()`, `ui.list().search().facet("tag", ..)`.
- **Плейсхолдеры** — `{argument}` = `act(Act::Paste).form(Part::Args)` с
  полями по числу аргументов; `{date}` = `cx.now()` + свой формат;
  `{uuid}` — энтропии в госте нет (PL4: WASI только файлы, `wasi:random`
  не импортируется); `{clipboard}`, `{selection}`, `{cursor}` — нет.
- **Раскрытие ключевого слова при наборе** — ввод в терминал плагину не
  виден.
- **Импорт/экспорт** — `field::path` в форме + `std::fs` внутри каталога
  данных; чужой JSON вне каталогов плагина — не прочитать без `cat`.

```rust
ViewEvent::Submit { part: Part::Args, row: Some(id), fields } => {
    let s = self.snippet(&id)?;
    let text = s.body.replace("{date}", &self.date(cx.now())).replace("{argument}", fields.get("arg"));
    let Some(sid) = cx.views().get(view).and_then(|c| c.session()) else { return Ok(()) };
    cx.sessions().send_text(sid, &text)?;                     // no submit; {cursor} impossible
}
```

### Чего не хватает

- **G-clipboard.** Чтение, запись, наблюдение буфера обмена; выделение
  терминала. (а) `cx.shell().copy(text)` (запись — дёшево, окно-источник
  известен по вызову), `clipboard.read()` по действию человека, поток
  изменений — уже сомнительно. (б) Запись: `detail.copy()` только по клику
  на пару; чтение: нет. (в) Отсутствующий ресурс; наблюдение — граница
  (демон не на той машине).
- **G-session-input.** Раскрытие ключевых слов, `{cursor}`. (в) Граница T4.
- **G-focus.** Вставка из палитры. (в) См. §6.
- **G-entropy.** `{uuid}`. (а) `wasi:random` или `cx.random()`. (б)
  `run(uuidgen)`. (в) Отсутствующий импорт, тривиальный.

### Вердикт

**Нет** для истории буфера обмена (ни одной из четырёх операций), **частично**
для сниппетов (каталог, поиск, аргументы, вставка из панели — да; ключевые
слова и половина плейсхолдеров — нет).

---

## 10. Warp Workflows и AI Command Search

### Что делает

(по `warpdotdev/workflows` и поиску по docs.warp.dev)
- YAML: `name`, `command` с `{{arg}}`, `tags`, `description`, `arguments[]`
  (`name`, `description`, `default_value`), `source_url`, `author`,
  `shells`;
- `ctrl-shift-r` или палитра → поиск по имени, описанию и тексту команды;
  форма аргументов; результат в текущий терминал;
- локальные в `~/.warp/workflows/`, публичные на commands.dev, общие через
  Warp Drive;
- AI command search: `#` в строке ввода, описание словами → предложение
  команды прямо в редакторе ввода, редактируется до запуска; классификатор
  естественного языка локально; контекст (cwd, история).

### На нашем API

- **Каталог** — YAML в `cx.paths().data` и в проекте (`.molf/workflows/`,
  корень открыт по `dirs`); `~/.warp/workflows` не открыт (PL4); импорт —
  `run(cat ~/.warp/workflows/x.yaml)`.
- **Поиск** — `ui.list(Part::Flows).search().facet("tag", ..)`: подстрока по
  `title` и `subtitle`, текст команды — в subtitle.
- **Форма аргументов** — `act(Act::Run).form(Part::Args).at(ROW)`;
  `render` строит `ui.form(Part::Args, args.iter().map(|a| field::line(&a.name, d!(&a.description)).value(a.default)))`
  для выбранного workflow — `row` в `Submit` называет строку.
- **Запуск в текущем терминале** — `send_text(ctx.session(), &resolved).submit()`;
  без `submit` — «вставить и дать поправить», как в Warp.
- **Поделиться** — `molf::fs::write_atomic` YAML в проект, `open_url(commands.dev)`.
- **AI command search** — `#` в строке ввода терминала плагину не виден.
  Панельный вариант: `ui.log(Part::Ask).channel(ch).input("q")` →
  `Stdin` → `cx.job(ask_llm, text)` (или `cx.net().post`) → ответ в канал и
  кнопка «Insert» = `send_text` без `submit`. Это «спросить в панели», не
  «набрать в строке».

```rust
ViewEvent::Submit { part: Part::Args, row: Some(id), fields } => {
    let f = self.flow(&id)?;
    let line = f.arguments.iter().fold(f.command.clone(), |c, a| c.replace(&format!("{{{{{}}}}}", a.name), fields.get(&a.name)));
    let Some(sid) = cx.views().get(view).and_then(|c| c.session()) else { return Ok(()) };
    cx.sessions().send_text(sid, &line)?;          // person reviews, presses Enter
}
```

### Чего не хватает

- **G-fs-outside.** `~/.warp/workflows`, `~/.config/...`. (а) Грант на
  путь в манифесте: `dirs = ["home:.warp/workflows"]`. (б) `cat` процессом
  — работает, читается как обход. (в) Отсутствующее право; `dirs` уже есть,
  словарь узкий.
- **G-focus.** Запуск workflow из палитры без панели. (в) См. §6.
- **G-session-input.** `#` в строке ввода. (в) Граница T4.

### Вердикт

**В основном**: workflows ложатся целиком (форма, поиск, YAML, вставка);
AI search существует только как панель, не как строка ввода.

---

## 11. Fig / Amazon Q autocomplete

### Что делает

(по README `withfig/autocomplete` и docs Amazon Q)
- спеки на сотни CLI: подкоманды, опции, аргументы с генераторами, которые
  запускают команды оболочки на каждое нажатие;
- интеграция с оболочкой читает буфер набранной строки и позицию курсора;
- всплывающее окно у курсора с описаниями и значками по мере набора;
- выбранное дополнение вставляется в буфер строки;
- только macOS, список поддерживаемых терминалов.

### На нашем API

- **Буфер строки и курсор** — плагин не видит ни нажатий, ни строки ввода
  (T4), ни OSC 133 границ промпта (их видит демон).
- **Всплывающее окно у курсора** — нет ни оверлея, ни позиции курсора.
- **Вставка выбранного** — `send_text` без `submit` вставляет, но не
  заменяет уже набранное (нужно послать backspace'ы — `send_text` шлёт
  текст через bracketed paste, не клавиши).
- **Спеки и генераторы** — `cx.process().run(..)` на каждый запрос;
  генераторы «на каждое нажатие» упрутся в лимит спавнов.
- **Обход** — «конструктор команды» в панели: поле `Stdin` с частичной
  строкой → дерево подкоманд/опций из спеки → `send_text`. Это не
  автодополнение, а справочник с кнопкой.

### Чего не хватает

- **G-session-input.** Буфер строки, курсор, событие «строка изменилась».
  (а) Ровно то, что Fig берёт из shell integration: текущая строка и
  курсор, по подписке, для сессии, где человек согласился. (б) Нет. (в)
  Граница T4 и «плагин не читает чужие терминалы»; при этом демон уже
  знает границы промпта по OSC 133 (T17), так что «строка ввода» — это
  чтение буфера строки оболочки, отдельная и большая тема.
- **G-layout.** Всплывающий список у курсора. (в) PL20 фаза 2 + позиция
  курсора терминала.
- **G-spawn-budget.** Генераторы на каждое нажатие. (в) Лимит хоста.

### Вердикт

**Нет**: автодополнение — это чтение ввода и оверлей у курсора, и обе
вещи за границей намеренно.

---

## 12. bottom / htop как панель

### Что делает

(по README `ClementTsang/bottom`)
- графики CPU по ядрам и среднее, память и swap во времени, сеть во
  времени, температуры; таблицы дисков и процессов;
- процессы: сортировка по колонкам, поиск с regex и выражениями
  (`cpu > 5 and mem < 100M`), режим дерева, группировка по имени, kill с
  выбором сигнала;
- обновление по умолчанию 1000 мс; зум окна времени; свои раскладки
  виджетов; basic-режим как htop; батарея, GPU; темы, конфиг.

### На нашем API

- **Источник данных** — `/proc` не открыт гостю (PL4). `run(ps)` раз в
  секунду — 60 спавнов в минуту и 60 аудит-строк; в `design.md` лимит
  назван примером «спавнов 30/мин». Честный путь — один долгий процесс:
  `spawn(cmd("sh").args(["-c", "while :; do ps -eo pid,ppid,pcpu,pmem,rss,comm --no-headers; echo ---; sleep 1; done"])).stdout(Framing::Lines).tag(Res::Ps).on_adopt(OnAdopt::Keep)`,
  для ядер — `mpstat -P ALL 1` тем же способом, память — `vmstat 1`, сеть —
  `sar -n DEV 1` или `cat /proc/net/dev` в том же цикле. Один спавн на
  источник, кадры строками в полосе `low`.
- **Таблица** — `ui.table(Part::Procs).columns([col("pid").number(), col("cpu").number(), col("mem").bytes(), col("cmd")]).sort("cpu", Desc).search().select(Select::Multi)`,
  `row(pid).parent(ppid)` даёт дерево — переключатель «tree» = `act(..).on(self.tree)`
  и `parent` только когда включён. Строки ключуются по `pid`; на тик SDK
  диффит ~500 строк, меняются `cpu`/`mem` почти у всех → ~500 `upsert`/с
  по 6 ячеек: порядок величины, который контракт обещает проверить
  («10 000 строк, 200 изменений/с, три окна»), выше на порядок по строкам
  в секунду — надо померить, не гадать. Сортировку по `cpu` после каждого
  патча делает хост.
- **Поиск** — подстрока хоста; `cpu > 5` — нет, но фасет «> 5 %» из
  `facet("load", ..)` со значением по порогам — грубо, но работает.
- **Kill** — `act(Act::Kill).form(Part::Signal).danger().at(ROW)` с
  `field::select("sig", ..)` → `run(kill -SIG pid).once(..)`.
- **Графики** — `cx.series(m!(cpu_core, n), Unit::Percent, mins(10), 600)`
  на ядро, `push(now, v)` из каждого кадра; `ui.chart(Part::Cpu).line().series(cores.iter().map(Series::id))`.
  Окно объявлено у серии; зум во время просмотра — нечем.
- **Проценты в ячейке** — колонки `number` хватит; прогресс-бар в ячейке
  вырезан.
- **Раскладка виджетов** — `split`/`tabs` из настроек плагина.

```rust
Event::Proc { proc, event: ProcEvent::Frame(f) } => match proc.tag() {
    Some(Res::Ps) => self.ps_buf.feed(f.bytes()),                 // rows until "---", then swap tables
    Some(Res::Mpstat) => if let Some((core, idle)) = parse_mpstat(f.bytes()) {
        self.cpu[core].push(cx.now(), 100.0 - idle);                // host prunes the window
    }
    _ => {}
}
Event::Proc { proc, event: ProcEvent::Lagged { dropped, .. } } => log::warn!("host dropped {dropped} frames"),
```

Если `ps`-цикл умер (`Exited`) — таблица замирает; автор ставит баннер и
`Backoff` на перезапуск; если плагин не успевает за кадрами — `Lagged`
с `drop-oldest`, таблица отстаёт, не копится.

### Чего не хватает

- **G-spawn-budget.** Опрос раз в секунду. (а) Либо `run(..).every(span)`
  во владении хоста без аудита на каждый тик, либо названные числа
  лимита, чтобы автор знал заранее. (б) Цикл в `sh -c` — работает и даже
  правильнее. (в) Лимит хоста без цифр.
- **G-fs-outside.** `/proc`. (б) `cat` в цикле. (в) PL4.
- **G-chart-zoom.** Зум окна времени зрителем. (а) Событие или состояние
  представления «окно графика». (б) Кнопки «10 мин / 1 ч», которые
  пересоздают серии — теряя историю. (в) Отсутствующее событие.
- **G-cell-progress.** Полоска в ячейке. (в) Вырезано намеренно.
- **G-table-load.** Не дыра, а невыполненное измерение: 500 `upsert`/с с
  сортировкой у хоста в трёх окнах. (а) Цифра. (в) Пункт 5 «проверить до
  заморозки» с другими числами.

### Вердикт

**В основном**: таблица, дерево, kill, графики, 1 с — ложатся через один
долгий процесс вместо опроса; не хватает зума и regex-фильтра, а цену
патчей надо померить.

---

## 13. SSH / Tailscale host manager

### Что делает

(по README `quantumsheep/sshs` и `tailscale.com/kb/1080/cli`)
- sshs: разбор `~/.ssh/config` (Host, HostName, User, Port, ProxyCommand,
  IdentityFile), список с поиском, подключение выбранного;
- tailscale: `status --json` (пиры: online, IP, ОС, владелец, путь
  direct/relay), `ssh host`, `ping`, `serve`/`funnel` (пробросы),
  `up`/`down`, `netcheck`, `whois`, `file cp`, `exit-node list`, `lock`.

### На нашем API

- **`~/.ssh/config`** — не открыт (PL4); `cx.process().run(cmd("cat").args([&home_cfg]))`
  в `job`, разбор свой; `cx.watch("~/.ssh")` тоже вне корней — вотчер не
  поставить, только `every(30 s)` перечитывать.
- **Статус пиров** — `run(tailscale status --json).every(10 s)` → `ui.table(Part::Hosts)`
  с `facet("state", ..)` online/offline, `.chip()` для пути.
- **Подключиться** — `cx.sessions().create(cmd("ssh").args([host]).cwd(home)).tag("ssh", host).reuse().start()`,
  `cx.view(view).reveal_session(s)`; повторный клик по тому же хосту
  вернёт живую сессию (`reuse`). Пароль/passphrase — в сессии, это
  терминал.
- **Пробросы** — `spawn(cmd("ssh").args(["-N", "-L", &spec, host])).tag(Res::Fwd(spec)).on_adopt(OnAdopt::Keep).stderr(Sink::Journal)`:
  переживает поколение, инвентарь в карточке плагина, таблица с `Stop` =
  `signal(Term)`. `serve`/`funnel` — `run`.
- **Ключи** — `run(ssh-keygen ...)` с формой; `ssh-add` требует
  `SSH_AUTH_SOCK` — `env-inherit` у демона; passphrase — в сессию.
- **`ping`, `netcheck`** — `run` → `ui.detail` или `ui.log().channel(proc.channel())`.
- **`file cp`** — `field::path` + `run`.

```rust
ViewEvent::Action { view, id: Act::Connect, rows, .. } => {
    let h = self.host(&rows[0])?;
    let s = cx.sessions().create(cmd("ssh").args([&h.alias])).tag("ssh", &h.alias).reuse().start()?;
    cx.view(view).reveal_session(s)?;             // from the palette there is no `view` to ask
}
ViewEvent::Action { id: Act::Forward, rows, .. } => {
    let spec = format!("{}:localhost:{}", self.cfg.local_port, self.host(&rows[0])?.port);
    cx.process().spawn(cmd("ssh").args(["-N", "-L", &spec, &rows[0]])).stderr(Sink::Journal)
        .tag(Res::Fwd(rows[0].clone())).on_adopt(OnAdopt::Keep).label("ssh -L").start()?;
}
```

Завис `tailscale status` (нет сети): `run` с `timeout(5 s)` → `TimedOut`,
таблица старая, баннер «статус устарел с {since}» — момент едет аргументом.

### Чего не хватает

- **G-fs-outside.** `~/.ssh/config`, `~/.ssh/known_hosts`, вотчер на них.
  (б) `cat` + опрос. (в) Отсутствующее право на путь.
- **G-focus.** «Подключиться к host» из палитры без панели. (в) См. §6.

### Вердикт

**В основном**: всё, кроме чтения домашнего каталога напрямую, ложится
без обходов, а пробросы с меткой ложатся лучше, чем у самих sshs.

---

## 14. tldr / cheat.sh

### Что делает

(по README `tldr-pages/tldr` и `chubin/cheat.sh`)
- tldr: страницы в Markdown с описанием и примерами с `{{arg}}`; платформы;
  клиенты с поиском, списком, обновлением кеша, локальным рендером,
  языками; кеш офлайн; архив страниц;
- cheat.sh: `curl cht.sh/tar`, `cht.sh/python/reverse+list`, `~keyword`
  поиск, `/1`, `/2` варианты, `/:list`, `/:learn`, `?Q` без комментариев,
  `?T` без цветов; клиент `cht.sh` с shell-режимом, историей, копированием в
  буфер, stealth-режимом по выделению; агрегация tldr, cheat, StackOverflow.

### На нашем API

- **Кеш tldr** — `cx.download().url(ARCHIVE).to(cx.paths().cache.join("tldr")).unpack(Unpack::Zip).tag(Res::Pages)`;
  `std::fs` по каталогу кеша в `job` → индекс команд в `cx.store()`.
- **Поиск команды** — `ui.list(Part::Cmds).search()` над индексом (несколько
  тысяч строк — ниже потолка). Для cheat.sh запрос нужен на сервере:
  `ui.log(Part::Ask).channel(ch).input("q")` → `Stdin` → `cx.net().get(format!("https://cht.sh/{q}?T"))`
  (`net = ["cht.sh"]`) — по `Enter`, для «спросить сервер» это нормально.
- **Показать страницу** — `ui.detail(Part::Page).title(d!(name)).subtitle(d!(desc)).pairs(examples.map(|e| pair(d!(e.desc), d!(e.cmd)).copy()))`:
  пример это пара «описание → команда», и **копирование делает хост** по
  `.copy()`. Ответ cheat.sh (произвольный текст) — `ui.text` mono.
- **Вставить в терминал** — `act(Act::Insert)` на паре? У `detail.pair`
  действий нет, только `copy`; значит примеры лучше как `ui.list` с
  `act(Act::Insert).key("enter").at(ROW)` и `act(Act::Copy)` — а `Copy` в
  контракте нет. Компромисс: список для вставки, `detail` для копирования
  — дубль одной страницы двумя частями.
- **`{{arg}}`** — форма по плейсхолдерам перед вставкой, как в §10.
- **Обновить кеш** — кнопка → повторный `download` с тем же тегом.

```rust
fn render(&self, view: &View, ui: &mut Ui) {
    let page = view.selection(Part::Cmds).first().and_then(|k| self.pages.get(k));
    ui.list(Part::Cmds).search().select(Select::Single).notify(Notify::SELECTION)
        .rows(self.index.iter().map(|c| row(&c.name).title(d!(&c.name)).subtitle(d!(&c.summary))));
    if let Some(p) = page {
        ui.list(Part::Examples).actions([act(Act::Insert, m!(insert)).key("enter").at(ROW)])
            .rows(p.examples.iter().enumerate().map(|(i, e)| row(i).title(d!(&e.desc)).subtitle(d!(&e.cmd))));
        ui.detail(Part::Copy).pairs(p.examples.iter().map(|e| pair(d!(&e.desc), d!(&e.cmd)).copy()));
    }
    ui.split(Part::Root, Axis::Row).parts([(Part::Cmds, 0.3), (Part::Right, 0.7)]);
}
```

### Чего не хватает

- **G-clipboard.** «Скопировать пример» как действие строки. (а)
  `act(..).copy(|r| r.cmd)` по образцу `.link(..)` — хост копирует, круга в
  гостя нет. (б) `detail.pair.copy()` — только в карточке, дубль части.
  (в) Отсутствующая форма действия (`shape::copy`), дёшево.
- **G-focus.** Вставка из палитры. (в) См. §6.

### Вердикт

**В основном**: кеш, индекс, поиск, страница, вставка, `{{arg}}` — да;
копирование через дубль, и это дыра в форме действия, а не в границе.

---

## 15. Zed extensions

### Что делает

(по docs.zed.dev; slash-команды расширений удалены в пользу MCP —
страница это подтверждает)
- языковые расширения: `language_server_command` (скачать бинарник:
  `latest_github_release`, `download_file`, `make_file_executable`),
  `language_server_initialization_options`, workspace configuration,
  `label_for_completion/symbol`, грамматики tree-sitter и запросы
  (highlights, brackets, outline, indents, injections), Node.js рантайм и
  npm-пакеты, wasm-песочница с рабочим каталогом;
- slash-команды (исторически): манифест `[slash_commands.x]` с
  `requires_argument`, `complete_slash_command_argument` — живое
  дополнение аргумента по мере набора, `run_slash_command` → текст с
  секциями для контекста ассистента, доступ к worktree (`read_text_file`,
  `shell_env`, `which`);
- темы: JSON по схеме `themes/v0.2.0` (семейство, appearance, цвета UI,
  синтаксис, ANSI терминала), Theme Builder;
- context servers (MCP): `context_server_command` → программа, аргументы,
  окружение; Zed запускает процесс и говорит по JSON-RPC через stdio;
  серверы из GitHub Releases или npm; `context_server_configuration` с
  инструкцией установки и схемой настроек.

### На нашем API

- **Установка сервера** — ровно `lsp-diag`: `job` → GitHub API →
  `cx.download().unpack().sha256().executable().tag(..)` →
  `spawn(..).stdin().stdout(Framing::ContentLength).tag(Res::Lsp(wt)).on_adopt(Restart)`.
  Node-рантайм и npm — `run(npm i -g ...)` в каталог данных, если `node`
  есть на машине; своего рантайма хост не носит.
- **Диагностика, символы** — `lsp-diag` показывает диагностику; completion,
  hover, go-to — потребителю нужен редактор, которого нет.
- **Грамматики, подсветка** — подсвечивать нечего: `text` не знает языка.
- **Slash-команды** — ассистента в molf нет; агент (`claude`, `codex`)
  живёт в сессии и читает свои команды из своих файлов
  (`.claude/commands/*.md`). Плагин может их **написать** в проект
  (`molf::fs::write_atomic` под `dirs = ["projects"]`) — это конфигурация
  чужой программы, не API. Живое дополнение аргумента — G-query-input, но
  в чужой строке ввода — G-session-input.
- **Темы** — тема molf это ядро (D14, D25, `settings`); в манифесте
  `contributes.settings` есть, `contributes.theme` нет. Плагин может
  положить JSON темы в каталог настроек? Нет: `~/.config/molf` не открыт.
- **MCP-серверы** — процесс с `Framing::JsonLines` (MCP stdio это
  newline-delimited JSON) плагин породить и держать с меткой может, но
  говорить с ним некому: агент в сессии сам запускает свои MCP-серверы по
  `.mcp.json`. Роль плагина — установить бинарник и **прописать его в
  конфиг агента** в проекте. Прокси «один сервер на все сессии» через
  плагин невозможен: агент говорит с сервером по stdio, а не с плагином.

```rust
// mcp-installer: the only honest shape — install and register, never speak
cx.job(resolve_release, platform).then(|this, cx, asset| {
    cx.download().url(&asset?.url).to(cx.paths().data.join("mcp-github")).executable().tag(Res::Dl)
        .then(|this, cx, done| {
            let root = viewed_root(cx)?;
            let mut mcp: Value = read_json(root.join(".mcp.json")).unwrap_or_default();
            mcp["mcpServers"]["github"] = json!({ "command": done?.path, "env": { "GITHUB_TOKEN": "${GITHUB_TOKEN}" } });
            molf::fs::write_atomic(root.join(".mcp.json"), serde_json::to_vec_pretty(&mcp)?)   // agent config, not ours
        });
    Ok(())
});
```

### Чего не хватает

- **G-agent-config.** Вклад в конфигурацию агента, который живёт в сессии
  (MCP-серверы, slash-команды, системные промпты). (а) Хостовое понятие
  «агент этой сессии и его конфиг» с функцией `agents.contribute(kind,
  spec)` или хотя бы согласованный путь. (б) Писать в `.mcp.json` и
  `.claude/commands` руками — привязка к одному агенту и его формату. (в)
  Отсутствующий ресурс; концептуально это роль (`roles` в `protocol.md`
  не спроектированы).
- **G-theme-contribution.** Тема из плагина. (а) `contributes.theme` в
  манифесте, хост читает JSON при установке. (б) Нет. (в) Отсутствующий
  вклад манифеста, не граница — тема данными в ядре уже есть (D25).
- **G-editor.** Completion, hover, go-to, подсветка. (в) Граница molf.

### Вердикт

**Частично**: установка и запуск серверов — полностью и уже написано;
всё, что даёт серверу потребителя (редактор, ассистент), и вклад тем — нет.

---

## Сводная таблица

| плагин | вердикт | дыры |
|---|---|---|
| 1. strider / session-manager | в основном / частично | G-query-input, G-editor, G-layout, G-cli-pipe, G-foreign-session-control, G-session-restore, G-session-info |
| 2. zjstatus | частично | G-layout, G-cli-pipe, G-spawn-budget, G-status-without-view, G-moment-format |
| 3. tmux-resurrect / continuum | частично | G-layout, G-session-info, G-session-output, G-session-restore |
| 4. telescope / fzf | частично | G-query-input, G-cursor-preview, G-layout, G-editor, G-focus |
| 5. lazygit | в основном | G-diff-view, G-cursor-preview, G-editor |
| 6. harpoon | в основном | G-focus, G-editor, G-layout |
| 7. nvim-dap / dap-ui | частично | G-editor, G-sockets, G-session-info, G-rpc-correlate |
| 8. asciinema | частично | G-session-output, G-session-input, G-focus |
| 9. Raycast clipboard / snippets | нет / частично | G-clipboard, G-session-input, G-focus, G-entropy |
| 10. Warp workflows / AI search | в основном | G-fs-outside, G-focus, G-session-input |
| 11. Fig / Amazon Q | нет | G-session-input, G-layout, G-spawn-budget |
| 12. bottom / htop | в основном | G-spawn-budget, G-fs-outside, G-chart-zoom, G-cell-progress, G-table-load |
| 13. SSH / Tailscale | в основном | G-fs-outside, G-focus |
| 14. tldr / cheat.sh | в основном | G-clipboard, G-focus |
| 15. Zed extensions | частично | G-agent-config, G-theme-contribution, G-editor |

Итог по вердиктам: полностью — 0; в основном — 6 (5, 6, 10, 12, 13, 14) и
strider из строки 1; частично — 7 (2, 3, 4, 7, 8, 15 и session-manager из
строки 1) плюс сниппеты из строки 9; нет — Fig и история буфера обмена из
строки 9. Ни один плагин не лёг целиком, но
причины делятся на три неравные кучи: намеренные границы (редактор,
раскладка, ввод терминала) — их не чинить; дыры SDK, которые спека уже
закрыла, а `sdk.md` потерял (контекст команды, адресат без `ViewId`);
и мелкие отсутствующие функции, каждая дешевле дня.

## Дыры, сведённые

| дыра | плагинов | что это | предложение |
|---|---|---|---|
| **G-focus** | 7 (4, 6, 8, 9, 10, 13, 14) | Команда палитры без панели не несёт сессию/окно-источник; `reveal_session`, `send_text` в «то, на что смотрят» некуда адресовать. Спека уже знает `context = "session"` (K11), `PluginCommand { origin }` и `window.reveal-session(owner, ..)` (PL27) — SDK их потерял | `HostEvent::Command { id, origin: Origin }` с `origin.session()` по `context` манифеста и `cx.origin(o).reveal_session(s)`/`.notify(..)` — адресат по вызову, не по представлению; D40 не нарушается |
| **G-editor** | 6 (1, 4, 5, 6, 7, 15) | Открыть файл на строке, брейкпоинты, пометки в тексте, completion | Граница molf, не чинить; закрепить в SDK одну идиому «`$EDITOR {file}:{line}` в сессию контекста» (шаблон в настройках, как у `lsp-diag`) |
| **G-layout** | 6 (1, 2, 3, 4, 6, 11) | Вкладки, панели, плавающие и модальные, закрыть себя, раскладка на чтение/запись | Граница W; отдельно вынести владельцу два дешёвых куска: «закрыть свою панель» (`cx.view(v).close()`) и модальный пикер (PL20, уже фаза 2) |
| **G-session-input** | 4 (8, 9, 10, 11) | Нажатия, буфер строки, курсор, раскрытие ключевых слов | Граница T4, не чинить в v1; записать как осознанный отказ с формулировкой «автодополнение в строке ввода — не плагин, а ядро или никогда» |
| **G-query-input** | 2 (1, 4; косвенно 15) | Текст запроса в плагин по мере набора: живой grep, ранжирование, глубокий поиск за потолком строк | Вернуть вырезанное как **новое** событие с дебаунсом хоста: `ViewEvent::Query { part, text }` по `.search(Search::Ask)`, плюс состояние части «ищу» и гарантия, что порядок публикации = порядок показа |
| **G-fs-outside** | 3 (10, 12, 13) | `~/.ssh`, `~/.warp`, `/proc` не открыты; `cat` процессом — обход | Расширить словарь `dirs` манифеста путями относительно дома с показом в карточке (`dirs = ["home:.ssh"]`); `/proc` оставить процессам |
| **G-clipboard** | 2 (9, 14) | Ни копировать по действию, ни читать | Дёшево и без круга в гостя: `shape::copy` у действия (`act(..).copy(|r| ..)`) по образцу `link`; чтение и наблюдение — нет (T6, демон не там) |
| **G-session-output** | 2 (3, 8) | Кадры или снимок текста сессии | Граница R5 намеренная; спросить владельца об одном исключении: «снимок текста сессии в файл» по действию с контекстом сессии — демон уже держит `GHOSTSNP` |
| **G-session-info** | 3 (1, 3, 7) | В `info` нет foreground-программы, pid; нет `rename` | Три поля/функции: `info.foreground`, `info.pid`, `sessions.rename` — демон знает всё три |
| **G-spawn-budget** | 3 (2, 11, 12) | Опрос раз в секунду против лимита спавнов и аудита на каждый запуск | Назвать числа в `protocol.md`; в SDK — идиома «долгий процесс с циклом» как рекомендованная форма опроса, либо `run(..).every(span, tag)` во владении хоста без аудита на тик |
| **G-cursor-preview** | 2 (4, 5) | Превью строки под курсором, просмотрщик с подсветкой | `Notify::CURSOR` с дебаунсом хоста и `source::file` у `log` с подсветкой по расширению — оба у хоста, круга в гостя на курсор нет |
| **G-cli-pipe** | 2 (1, 2) | Сообщение плагину из CLI или другого плагина | `molf plugin send <id> <payload>` → `HostEvent::Message { from, payload }`; плагин→плагин — не сейчас |
| **G-session-restore** | 2 (1, 3) | Каталог завершённых сессий, воскрешение с раскладкой, от имени человека | Половина у демона уже есть (снимки, cwd); не расширять API, а записать в vision, что «воскрешение» — ядро, не плагин |
| **G-foreign-session-control** | 1 (1) | Закрыть/сигналить чужую сессию | Не давать; ядро имеет `SwitchSession`, kill — человек |
| **G-diff-view** | 1 (5) | Дифф с выделением диапазона строк и ханков | Пока люк `text` с действиями на строках; архетип `diff` — если ядро Source Control (PL21) его всё равно строит, отдать плагинам тем же интерфейсом |
| **G-sockets** | 1 (7) | TCP-адаптеры | Граница; в SDK назвать обход мостом процессом |
| **G-rpc-correlate** | 1 (7) | Запрос→ответ с таймаутом для stdio-протоколов | `proc.request(msg).timeout(span).then(..)` в SDK поверх `jsonrpc` — LSP, DAP и MCP пишут одно и то же |
| **G-agent-config** | 1 (15) | Вклад в конфиг агента сессии (MCP, команды) | Сформулировать как роль (`roles`), после того как роли спроектированы; до этого — запись в `.mcp.json` как известный обход |
| **G-theme-contribution** | 1 (15) | Тема из плагина | `contributes.theme` в манифесте; тема данными уже есть (D25) |
| **G-status-without-view** | 1 (2) | Кому публикует полосу плагин без панели | Дописать в `protocol.md`: `status.publish` с `view = 0` — во все окна |
| **G-chart-zoom** | 1 (12) | Зритель меняет окно графика | Состояние представления «окно» у хоста, серия хранит максимум; события не нужно |
| **G-cell-progress** | 1 (12) | Прогресс в ячейке | Оставить вырезанным |
| **G-entropy** | 1 (9) | `uuid`, джиттер | Импорт `wasi:random` — одна строка мира |
| **G-moment-format** | 1 (2) | Абсолютный формат `moment` | Указать в `types.arg`, что `moment` переводится и абсолютно, и относительно, по ключу каталога |
| **G-table-load** | 1 (12) | 500 `upsert`/с с сортировкой хоста | Добавить в пункт 5 «проверить до заморозки» вторую цифру |

Что видно поверх таблицы. Больше всего плагинов бьётся не о границы, а
о **G-focus** — и это единственная дыра, которая закрыта в спеке и открыта
в SDK: `sdk.md` знает `HostEvent::Command(Act)` без контекста и
`cx.view(v).reveal_session`, а `docs/spec/plugins.md` знает `origin`,
`context = "session"` и `reveal-session(owner, ..)`. Вторая по весу
группа — граница «нет редактора», о которую бьются плагины Neovim по
определению; её не чинить, но одну идиому стоит закрепить. Третья —
**G-query-input**: вырезанный `filter` не понадобился пяти тяжёлым задачам,
но нужен каждому пикеру, а пикер — самая частая форма плагина в этом мире.

## Источники

- strider: `github.com/zellij-org/zellij/blob/main/default-plugins/strider/src/main.rs`
- session-manager: `zellij.dev/documentation/session-resurrection`;
  API: `zellij.dev/documentation/plugin-api-commands`, `plugin-api-events`
- zjstatus: `github.com/dj95/zjstatus`
- tmux-resurrect: `github.com/tmux-plugins/tmux-resurrect`; continuum:
  `github.com/tmux-plugins/tmux-continuum`
- telescope: `github.com/nvim-telescope/telescope.nvim`; fzf: `github.com/junegunn/fzf`
- lazygit: `github.com/jesseduffield/lazygit`
- harpoon: `github.com/ThePrimeagen/harpoon/tree/harpoon2`
- nvim-dap: `github.com/mfussenegger/nvim-dap`; dap-ui: `github.com/rcarriga/nvim-dap-ui`
- asciinema: `github.com/asciinema/asciinema`
- Raycast: `manual.raycast.com/clipboard-history`, `manual.raycast.com/snippets`
- Warp: `github.com/warpdotdev/workflows`; AI search — `docs.warp.dev/terminal/input/classic-input`,
  `warp.dev/blog/easier-ai-suggestions-in-your-terminal`
- Fig / Amazon Q: `github.com/withfig/autocomplete`
- bottom: `github.com/ClementTsang/bottom`
- sshs: `github.com/quantumsheep/sshs`; tailscale: `tailscale.com/kb/1080/cli`
- tldr: `github.com/tldr-pages/tldr`; cheat.sh: `github.com/chubin/cheat.sh`
- Zed: `zed.dev/docs/extensions/languages`, `.../mcp-extensions`,
  `.../themes`, `.../slash-commands` (страница об удалении)
