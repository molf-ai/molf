# Реальные сложные плагины: что им понадобилось от хоста

Отчёт-исследование к пяти задачам из `tasks.md`. Вопрос владельца был: «можешь
ещё поискать решения для плагинов или как их делают обычно». Ниже — как эти
пять вещей сделаны в реальных, живых продуктах, какие возможности хоста им
понадобились, где у них болит, и что из их находок для нас сильно проще, чем
то, что мы придумываем.

Что я читал руками (с указанием файлов и строк):

- **Zellij** — склонировал `zellij-org/zellij@a162323` (2026-09-10) в
  scratchpad, читал исходники. Это ближайший к нам проект: терминальный
  воркспейс, плагины — wasm, событийная модель `update(Event) -> bool` + `render`.
- **Zed** — `references/zed@8ee36b6`. Плагины — wasm-компоненты на WIT,
  wasmtime 48. Самый близкий к нам по *технологии*.
- **Lapce** — исходники плагинной подсистемы уже лежали в scratchpad
  (`scratchpad/lapce/*.rs`). Единственный редактор, где wasm-плагин **сам**
  заказывает запуск LSP-сервера.
- **VS Code** — `references/vscode@7d0a3d70`.

Остальное — веб и чтение чужих исходников через сеть, ссылки по месту.

---

## Как читать

- **Часть 0** — вывод в одном абзаце.
- **Части 1–5** — разбор по продуктам: Zellij (подробно, он ближе всех),
  Zed, Lapce, VS Code, оркестраторы агентов.
- **Части 6–9** — отдельные находки: потоки без сокетов (Nushell),
  «один импорт вместо WIT-мира», что значит «мёртв между вызовами»,
  и мелочи, убирающие половину работы.
- **Часть 10 — ответ (б)**: минимальный набор возможностей хоста, что в
  `models.md` лишнее и чего не хватает.
- **Части 11–13** — тяжёлые расширения VS Code, экосистема Neovim,
  необычные хосты (Raycast, Obsidian, Tauri, Emacs, tmux, Nushell).
- **Часть 14 — ответ (а)**: сводная таблица задача × плагин × API.
- **Часть 15 — ответ (в)**: пять идей «сильно проще» плюс три мелких.
- **Часть 16** — чего из наших требований не делает никто.

# Часть 0. Главный вывод, если читать только один абзац

Ни один из живых продуктов **не даёт плагину «жить своей жизнью» с сокетами и
потоками**. Все они вместо этого перенесли тяжёлую механику в хост и оставили
плагину роль «решателя»: плагин говорит *что* и *где*, хост *делает* и
присылает результат событием. Разница между ними — только в том, насколько
крупные куски механики вынесены в хост.

Три примера одной и той же идеи:

- **Zed**: плагин не держит LSP-сервер. Он возвращает структуру
  `Command { command, args, env }` — и всё. Процесс поднимает и по stdio
  говорит ядро Zed (`references/zed/crates/lsp/src/lsp.rs:429-464`).
- **Lapce**: плагин вызывает `StartLspServer { server_uri, server_args, options }`,
  а хост поднимает процесс, делает `Content-Length`-обрамление и проксирует
  запросы (`scratchpad/lapce/psp.rs:993-1023`).
- **Zellij**: плагину вообще нечем держать долгий процесс — есть только
  «запусти и получи весь вывод разом» и «открой команду фоновой панелью
  терминала».

Это ровно противоположно тому, о чём просит владелец («дайте сокеты и либы»).
И мне кажется, что правы и он, и они — но про разные вещи; об этом в конце.

---

# Часть 1. Zellij — разобрано подробно

Почему подробно: у Zellij ровно наша конструкция. Плагин — wasm, событийная
модель `update(Event) -> bool` (вернул `true` — хост зовёт `render`), UI
рисуется в терминал, всё внутри демона (zellij-server), окна — клиенты.

## 1.1 Как устроен транспорт: **один-единственный хостовый импорт**

Самая красивая находка Zellij. Весь API плагина — это одна функция:

```rust
// zellij-server/src/plugins/zellij_exports.rs:159-163
pub fn zellij_exports(linker: &mut Linker<PluginEnv>) {
    linker
        .func_wrap("zellij", "host_run_plugin_command", host_run_plugin_command)
        .unwrap();
}
```

Гость сериализует команду в protobuf, **печатает её в свой stdout**, зовёт
`host_run_plugin_command()`; хост вычитывает stdout, декодирует, исполняет. Если
у команды есть ответ — хост **пишет его в stdin плагина**, гость дочитывает:

```rust
// zellij-tile/src/shim.rs:1890-1912 — пример возвращающей команды
pub fn get_pane_scrollback(pane_id: PaneId, get_full_scrollback: bool) -> Result<PaneContents, String> {
    let plugin_command = PluginCommand::GetPaneScrollback { pane_id, get_full_scrollback };
    object_to_stdout(&protobuf_plugin_command.encode_to_vec());
    unsafe { host_run_plugin_command() };
    let response_bytes = bytes_from_stdin()?;      // ответ пришёл через stdin
    ...
}
```

Лапце сделал то же самое: `linker.func_wrap("lapce", "host_handle_rpc", ...)`
(`scratchpad/lapce/wasi.rs:503`), только протокол — JSON-RPC, а не protobuf.

**Чем это ценно для нас.** Ни одного WIT-типа в ABI. Добавить команду — значит
добавить вариант в protobuf-енум, а не пересобирать мир. Версионирование
плагинов становится задачей protobuf (поля с номерами, `reserved 43;` прямо
видно в `zellij-utils/src/plugin_api/event.proto:11`), а не «WIT-мир v0.7 против
v0.8», где Zed вынужден держать десяток параллельных биндингов
(`crates/extension_host/src/wasm_host/wit/since_v0_*.rs`).
**Чем плохо.** Ты теряешь типы на границе, теряешь ресурсы (handles) и теряешь
всякую надежду на потоки: stdout — это один буфер, а не канал.

## 1.2 Полный список возможностей, которые Zellij даёт плагину

~200 функций в `zellij-tile/src/shim.rs`. Сгруппирую по тому, что нам важно.

| Возможность | Как выглядит | Ждёт ли | Файл |
|---|---|---|---|
| Разовый процесс | `run_command(cmd, context)` / `run_command_with_env_variables_and_cwd(...)` | нет; результат приходит событием `RunCommandResult(exit, stdout, stderr, context)` | `shim.rs:829, 843` |
| Процесс без ответа | `exec_cmd(cmd)` | нет, ответа вообще нет | `shim.rs:819` |
| **Долгий процесс** | `open_command_pane_background(CommandToRun, context) -> Option<PaneId>` — команда запускается **фоновой панелью терминала** | панель живёт сама | `shim.rs:787` |
| Стдин долгого процесса | `write_to_pane_id(bytes, pane_id)`, `write_chars_to_pane_id` | нет | `shim.rs:1922, 1930` |
| Вывод долгого процесса | `get_pane_scrollback(pane_id, full)` — синхронный «дай экран/скроллбек»; плюс событие `PaneRenderReport(HashMap<PaneId, PaneContents>)` — подписка на отрисовку чужих панелей | опрос или событие | `shim.rs:1890`; `zellij-utils/src/data.rs:1022` |
| Сигналы процессу | `send_sigint_to_pane_id`, `send_sigkill_to_pane_id`, `get_pane_pid` | нет | `shim.rs:1938, 1946, 1954` |
| HTTP | `web_request(url, verb, headers, body: Vec<u8>, context)` | нет; событие `WebRequestResult(status, headers, body, context)` | `shim.rs:863` |
| Таймер | `set_timeout(secs: f64)` — одноразовый; событие `Timer(elapsed)` | нет | `shim.rs:811` |
| Файловый вотчер | `watch_filesystem()` — включает подписку на **весь cwd сессии**; события `FileSystemCreate/Read/Update/Delete` | нет | `shim.rs:1732` |
| Фоновый воркер | `post_message_to(PluginMessage)` → воркер; `post_message_to_plugin(...)` → обратно, событие `CustomMessage` | нет | `shim.rs:2876, 2884` |
| Диск | WASI preopen: `/host` (cwd сессии), `/data` (данные плагина), `/cache` | синхронно | `zellij-server/src/plugins/plugin_loader.rs:432-434` |
| Сессии/панели | `open_terminal`, `open_command_pane*`, `close_pane_with_id`, `focus_pane_with_id`, `rename_*`, `new_tab*` — ~60 функций | нет | `shim.rs` везде |
| Конфиг | конфигурация плагина — `BTreeMap<String,String>` в `load()`; событие `PluginConfigurationChanged`; `reconfigure(new_config, save)` | — | `lib.rs:31`, `shim.rs:1815` |
| Уведомления / статус | **нет вообще.** Рисуй сам в своей панели | — | — |
| Секреты | **нет.** Есть `get_session_environment_variables()` | — | `shim.rs:188` |
| Открыть браузер | **нет импорта.** Штатный плагин `share` делает `run_command(&["xdg-open", url])`, предварительно проверив наличие через `run_command(&["xdg-open","--help"])` | — | `default-plugins/share/src/main.rs:349, 378-382` |
| Пайпы (внешний вход) | экспорт `pipe(PipeMessage) -> bool`; `zellij pipe` из CLI, `pipe_message_to_plugin`, `block_cli_pipe_input` / `unblock_cli_pipe_input` / `cli_pipe_output` | — | `lib.rs:41`, `shim.rs:1637-1669` |

Права — 17 штук, грубые, на всю категорию, спрашиваются у человека модальным
окном: `ReadApplicationState, ChangeApplicationState, OpenFiles, RunCommands,
OpenTerminalsOrPlugins, WriteToStdin, WebAccess, ReadCliPipes,
MessageAndLaunchOtherPlugins, Reconfigure, FullHdAccess, StartWebServer,
InterceptInput, ReadPaneContents, RunActionsAsUser, WriteToClipboard,
ReadSessionEnvironmentVariables` (`zellij-utils/src/plugin_api/plugin_permission.proto:5-22`).

## 1.3 Как Zellij исполняет плагин

- Движок — **wasmi 1.1**, интерпретатор, не wasmtime (`zellij-server/Cargo.toml:44,49`).
  Переехали с wasmtime в 0.42 ([PR #4449](https://github.com/zellij-org/zellij/pull/4449)):
  компиляция «была секунды — стала единицы миллисекунд», пропала возня с кэшем
  скомпилированных модулей, упал размер бинарника и потребление памяти, стало
  можно паковать в Debian. Цена признана честно: «плагины стали медленнее на
  счётных задачах, но для UI это не заметно человеку». До wasmtime был wasmer
  (`CHANGELOG.md:300`). Три движка за три года — полезное напоминание, что
  выбор движка обратим.
- Исполнение — **пул потоков с закреплением**: `PinnedExecutor`, `plugin_id`
  намертво привязывается к потоку (`zellij-server/src/plugins/pinned_executor.rs:13-35`),
  `max_threads = num_cpus::get().max(4).min(16)`
  (`zellij-server/src/plugins/wasm_bridge.rs:229`). Закрепление сделано не ради
  изоляции, а чтобы память плагина освобождалась тем же потоком, который её
  выделил — иначе фрагментация аллокатора (из текста PR #4449).
- Вызов — строго синхронный и последовательный:
  ```rust
  // zellij-server/src/plugins/wasm_bridge.rs:2151-2172
  let update = instance.get_typed_func::<(), i32>(&mut store, "update")?;
  wasi_write_object(store.data(), &protobuf_event.encode_to_vec())?;
  let should_render = update.call(&mut store, ())? == 1;
  if rows > 0 && columns > 0 && should_render {
      let rendered_bytes = instance
          .get_typed_func::<(i32, i32), ()>(&mut store, "render")
          .and_then(|render| render.call(&mut store, (rows as i32, columns as i32)))
          .and_then(|_| wasi_read_string(store.data()))?;
  }
  ```
- **Никакого надзора нет.** Ни fuel, ни epoch — грепом по
  `zellij-server/src/plugins/` находится только `StoreLimits`
  (`plugin_loader.rs:479-487`: 1 инстанс, 4 памяти, 16 МБ на память, 16 таблиц).
  Плагин, ушедший в бесконечный цикл, съедает свой закреплённый поток
  навсегда. В CHANGELOG есть след этой боли:
  «fix: release a CLI pipe when the plugin handling it crashes, instead of
  blocking the `zellij pipe` client until the plugin is unloaded»
  ([PR #5537](https://github.com/zellij-org/zellij/pull/5537)).

## 1.4 Что мне кажется главным у Zellij: инстанс на *клиента*

```rust
// zellij-server/src/plugins/plugin_map.rs:31-40
pub struct PluginMap {
    plugin_assets: HashMap<
        (PluginId, ClientId),
        (Arc<Mutex<RunningPlugin>>, Arc<Mutex<Subscriptions>>,
         HashMap<String, UnboundedSender<MessageToWorker>>),
    >,
}
```

Ключ — пара `(плагин, клиент)`. Три окна с одной панелью — **три независимых
wasm-инстанса со своей памятью**. Ответ Zellij на «состояние не должно
путаться между окнами» — «не шарь состояние вообще».

Это ровно то требование, которое у нас в задачах 1.7, 2.6, 3.5, 4.7, 5.7. И
цена его честная: общее состояние (один LSP на worktree, одна очередь задач,
один сокет докера) в такой модели жить внутри плагина **не может**. Оно должно
жить либо в хосте, либо на диске, либо в отдельном процессе. Zellij выбирает
«в хосте» — потому что у него общее состояние (панели, сессии) и так хостовое.

## 1.5 «Воркеры» — механизм есть, им никто не пользуется

`register_worker!` инстанцирует **тот же самый .wasm ещё раз**, со своим
`Store`, и зовёт в нём именованный экспорт (`zellij-server/src/plugins/plugin_worker.rs:23-41`).
Общей памяти с основным инстансом нет, обмен — сообщениями. Это буквально
«модель 1(б) рабочие инстанции» из нашего `models.md`.

Но: греп по `default-plugins/` показывает, что `register_worker` используется
**только в `fixture-plugin-for-tests`**. Ни `strider` (файловый менеджер, на
котором воркеры и демонстрировались в документации), ни `session-manager`, ни
`plugin-manager` их больше не используют. Механизм есть — практика от него
ушла. Плюс сам цикл воркера содержит классическую ошибку: синхронный
`work_function.call(&mut self.store, ())` вызывается внутри `runtime.spawn`
(`plugin_worker.rs:36-38, 54-58`), то есть блокирующий wasm держит рабочий
поток tokio.

## 1.6 Как Zellij делает UI: снимок данными, но по текстовому протоколу

Плагин в `render(rows, cols)` **печатает в stdout** — хост скармливает это
своему же терминальному эмулятору. Но «виджеты» передаются не отрисованными, а
специальными DCS-последовательностями, которые парсер Zellij перехватывает:

```rust
// zellij-tile/src/ui_components/text.rs:434-435
pub fn print_text(text: Text) { print!("\u{1b}Pztext;{}\u{1b}\\", text.serialize()) }
// ribbon.rs:5 — "\u{1b}Pzribbon;{}\u{1b}\\";  table.rs:41 — "\u{1b}Pztable;{}"
```

То есть у них **гибрид**: «рисуй как хочешь ANSI» плюс «объяви виджет данными,
хост нарисует темой». Наш чистый снимок данными строже и, по-моему, лучше — но
идею «плагин может при желании нарисовать кусок сам» стоит держать в уме
(иначе задача 5.5 со sparkline упирается в «нет узла — нет графика»).

## 1.7 Чего Zellij не может, если приложить к нашим пяти задачам

| Задача | Что ломается у Zellij |
|---|---|
| 1. LSP со stdio | **Невозможна.** Долгий процесс — только `open_command_pane_background`, а это PTY (`zellij-server/src/os_input_output_unix.rs:264 openpty(...)`). Через PTY бинарный JSON-RPC c `Content-Length` не проходит: эхо, `\n`→`\r\n`, line discipline. Читать можно только «экран», а не поток байт |
| 1. Скачивание 40–200 МБ | **Невозможно с прогрессом.** `web_request` буферизует тело целиком в память и возвращает одним событием (`zellij-server/src/background_jobs.rs:354-420`, `isahc`). Ни прогресса, ни отмены, ни `dest-path`. Плюс 16 МБ лимит на память инстанса — тело в гостя не влезет |
| 2. GitHub PR | Почти возможна: `web_request` + `set_timeout` для device-flow-опроса. Нет секретов (токен придётся класть в `/data` руками), нет ETag-кэша (свой), нет отмены запросов |
| 3. Оркестратор | **Лучше всех.** Именно под это Zellij и заточен: `open_command_pane` в нужном cwd, `write_chars_to_pane_id` для промпта, `send_sigint_to_pane_id` для Ctrl-C, `get_pane_scrollback`/`PaneRenderReport` для «последних 20 строк», `get_pane_running_command`/`get_pane_cwd` для восстановления после рестарта |
| 4. Раннер | Живой вывод — только через панель терминала (тогда вывод рисует хост, а не плагин) или опросом `get_pane_scrollback`. Своего ANSI-парсера не нужно — но и своей вкладки с фильтром не сделать |
| 5. Docker | **Невозможна.** Нет unix-сокета, нет потокового HTTP. Остаётся `docker` CLI: `open_command_pane_background("docker logs -f")` и читать экран |

Единственное, о чём стоит сказать вслух: **Zellij решает 1 задачу из 5 хорошо
и 2 из 5 частично.** Именно потому, что у него нет долгоживущих потоков. Это
не аргумент «значит и нам не надо» — это аргумент «значит одного
`run_command` мало».

---

# Часть 2. Zed — wasm-компоненты на WIT, наша технология

Zed — единственный из живых, кто уже сделал то, что делаем мы: плагины на
component model, WIT, wasmtime 48. Поэтому его ограничения — это ровно те
грабли, на которые мы наступим.

## 2.1 Что Zed даёт расширению

Мир расширения — `references/zed/crates/extension_api/wit/since_v0.8.0/`.

| Возможность | Сигнатура WIT | Файл |
|---|---|---|
| Процесс | `run-command: func(command: command) -> result<output, string>` — «запусти, дождись, забери stdout/stderr целиком» | `process.wit:1-28` |
| HTTP | `fetch: func(req: http-request) -> result<http-response, string>` | `http-client.wit:55` |
| **Потоковый HTTP** | `resource http-response-stream { next-chunk: func() -> result<option<list<u8>>, string>; }` + `fetch-stream: func(req) -> result<http-response-stream, string>` | `http-client.wit:57-66` |
| **Скачать файл** | `download-file: func(url, file-path, file-type: downloaded-file-type) -> result<_, string>`, где тип = `gzip \| gzip-tar \| zip \| uncompressed` — распаковка на стороне хоста | `extension.wit:22-32, 57` |
| Сделать исполняемым | `make-file-executable: func(filepath) -> result<_, string>` | `extension.wit:62` |
| GitHub-релизы | `latest-github-release(repo, options) -> result<github-release, string>`, `github-release-by-tag-name(repo, tag)`; в ассете есть `digest: option<string>` | `github.wit:1-36` |
| npm/node | `node-binary-path`, `npm-package-latest-version`, `npm-package-installed-version`, `npm-install-package` | `nodejs.wit:1-12` |
| Платформа | `current-platform: func() -> tuple<os, architecture>` | `platform.wit:21` |
| Файлы | ресурс `worktree` — `read-text-file`, `which(binary)`, `shell-env`, `root-path` — **только чтение** | `extension.wit:68-79` |
| Настройки | `get-settings(path, category, key) -> result<string,string>` — JSON строкой | `extension.wit:51` |
| Прогресс установки | `set-language-server-installation-status(name, none \| downloading \| checking-for-update \| failed(string))` | `extension.wit:34-44, 64` |
| Хранилище | `resource key-value-store { insert: ... }` — **только запись**, чтения нет вовсе | `extension.wit:87-91` |
| Уведомления, UI, таймеры, сокеты, вотчер | **нет ничего** | — |

Обратите внимание на две вещи, которые нам прямо в дело:

1. **`download-file` с распаковкой на стороне хоста.** Не «дай мне сокет,
   я сам скачаю» — а «скачай вот это туда и распакуй, вот тип архива».
   Байты вообще не проходят через память гостя. Это ровно наш `molf:download`
   из `models.md`, и он подтверждается практикой.
2. **`fetch-stream` с `next-chunk()`.** Потоковое тело сделано **не** через
   `wasi:io/streams`, а самым тупым способом: ресурс с методом «дай следующий
   кусок», который блокирует. Гостю не нужен ни реактор, ни `poll`.

## 2.2 Как Zed исполняет расширение — и почему это важнее всего остального

```rust
// references/zed/crates/extension_host/src/wasm_host/wit/since_v0_8_0.rs:39-53
wasmtime::component::bindgen!({
    imports: { default: async | trappable },
    exports: { default: async },
    path: "../extension_api/wit/since_v0.8.0",
    ...
});
```

Все импорты объявлены асинхронными **на стороне хоста**: `download_file`
реально делает `http_client.get(...).await` и потоково распаковывает
(`since_v0_8_0.rs:1074-1147`), `run_command` — `Command::output().await`
(`since_v0_8_0.rs:900-919`).

А гость об этом **ничего не знает**: в `crates/extension_api/src/extension_api.rs`
`wit_bindgen::generate!` вызывается без `async`, `trait Guest` — обычные
синхронные функции. Автор расширения пишет

```rust
zed::download_file(&url, &version_dir, file_type)?;   // просто вызов, без .await
zed::make_file_executable(&binary_path)?;
```

Это и есть «модель 1» из нашего `models.md` — файбер: гость блокируется,
его стек паркуется, поток хоста свободен. **Работающее подтверждение, что
модель 1 реализуема на wasmtime 48 и живёт в продакшене.**

Надзор у них при этом почти никакой:

```rust
// references/zed/crates/extension_host/src/wasm_host.rs:573-590
executor.spawn(async move {
    const EPOCH_INTERVAL: Duration = Duration::from_millis(100);
    loop { executor2.timer(EPOCH_INTERVAL).await; engine.increment_epoch(); }
}).detach();
// wasm_host.rs:677-678
store.set_epoch_deadline(1);
store.epoch_deadline_async_yield_and_update(1);
```

То есть эпоха не убивает, а **кооперативно отдаёт управление** каждые ~100 мс.
Ни `fuel`, ни `StoreLimits`, ни жёсткого дедлайна на вызов в
`crates/extension_host` нет. Зависший в счётном цикле гость будет вечно
yield-иться и жрать CPU, но не заблокирует раннтайм.

Каждое загруженное расширение — **один актор**: одна tokio-задача владеет
`Store` и разбирает очередь вызовов из `mpsc`:

```rust
// references/zed/crates/extension_host/src/wasm_host.rs:695-721
let extension_task = async move {
    while let Some(call) = rx.next().await { (call)(&mut extension, &mut store).await; }
};
```

Вызовы строго сериализованы. Никакой реентерабельности — как у нас сегодня.

## 2.3 Права

`crates/extension_host/src/capability_granter.rs` — `run-command`,
`download-file`, `npm-install-package` требуют И декларации в манифесте,
И выданного пользователем capability. А вот **`fetch`/`fetch-stream` не
ограничены ничем** (`since_v0_8_0.rs:633-667`) — любое расширение может ходить
куда угодно по HTTP. Асимметрия любопытная: они решили, что «запустить
процесс» опаснее, чем «сходить в сеть». Нам, я думаю, надо ровно наоборот или
хотя бы симметрично: allowlist доменов из манифеста, как в нашем `models.md`.

Файловая система — preopen **только** рабочей папки расширения
(`wasm_host.rs:733-754`), плюс отдельная защита от побега через `..` и симлинки
(`writeable_path_from_extension`, `wasm_host.rs:756-807`, с тестами).

## 2.4 Чего у расширения Zed нет — и это ответ на вопрос владельца

**У расширения нет никакой жизни между вызовами.** Весь мир — это `export`-ы
вида «запрос → ответ», которые зовёт хост (`extension.wit:19-178`). Нет
`tick`, нет `on-interval`, нет способа зарегистрировать колбэк. Плагин
**буквально мёртв между вызовами** — то, чего владелец не хочет.

Состояние в памяти при этом сохраняется (актор и его `Store` живут), и
расширения этим пользуются:

```rust
// references/zed/extensions/proto/src/language_servers/protols.rs
pub(crate) struct ProtoLs { cached_binary_path: Option<String> }
```

При перезагрузке расширения актор дропается (`impl Drop for WasmExtension`
закрывает канал, `wasm_host.rs:62-76`), `Store` уничтожается, кэш теряется.
Именно поэтому все расширения Zed **кэшируют на диске, а не в памяти**:
каталог `{server-name}-{version}/`, и перед скачиванием четыре ступени
проверки — настройка `binary.path` → `cached_binary_path` в памяти →
`worktree.which(name)` в `$PATH` → только потом сеть.

## 2.5 Как Zed решает задачу 1 (LSP) — и это главное заимствование

**Расширение не держит сервер.** Оно возвращает структуру:

```wit
// extension.wit:94
language-server-command: func(language-server-id: string, worktree: borrow<worktree>)
    -> result<command, string>;
```

Дальше:
- `crates/language_extension/src/extension_lsp_adapter.rs:158-257` превращает
  `wit::Command` в `LanguageServerBinary`;
- `crates/project/src/lsp_store.rs:520-529` зовёт `lsp::LanguageServer::new(...)`;
- `crates/lsp/src/lsp.rs:429-464` — `Stdio::piped()` и `.spawn()`.

Процесс, обрамление `Content-Length`, реконнект, отправка `didChange` — всё
делает **ядро**. Расширение вызывается один раз, чтобы сказать «вот путь,
вот аргументы, вот env».

Вывод для нас по задаче 1: **если у нас в ядре и так будет LSP-клиент
(а он нужен для редактора), то плагину stdio-поток к серверу не нужен
вообще.** Но у нас редактора нет — значит либо LSP-клиент в хост (большой
кусок, который нужен ровно одному плагину), либо всё-таки поток. См. раздел
про Lapce ниже.

## 2.6 Задачи Zed (к нашей задаче 4)

- Схема — `crates/task/src/task_template.rs:22-81`: `label, command, args, env,
  cwd, use_new_terminal, allow_concurrent_runs, reveal, hide, tags, shell, save,
  hooks`. **Полей зависимостей нет.**
- Зависимости отвергнуты явно, а не «просто не сделаны». При импорте
  `tasks.json` из VS Code:
  ```rust
  // crates/task/src/vscode_format.rs:94-100
  if self.other_attributes.contains_key("dependsOn") {
      log::warn!("Skipping deserializing of a task `{}` with the unsupported `dependsOn` key", self.label);
      return Ok(None);
  }
  ```
- Исполнение — всегда PTY-терминал (`crates/project/src/terminals.rs:64-95`),
  никакой отдельной панели с логом.

---

# Часть 3. Lapce — единственный, где wasm-плагин заказывает LSP

Lapce — редактор на Rust, плагины — wasm (WASI p1). Исходники плагинной
подсистемы лежат в `scratchpad/lapce/`.

Транспорт тот же, что у Zellij: один импорт `host_handle_rpc`
(`scratchpad/lapce/wasi.rs:503`), поверх — JSON-RPC через stdout/stdin.

Интересны четыре метода, которые хост принимает от плагина
(`scratchpad/lapce/psp.rs:960-1080`):

| Метод | Что делает |
|---|---|
| `ExecuteProcess { program, args }` | `std::process::Command::new(...).output()` — синхронно, весь вывод разом (`psp.rs:970-982`) |
| **`StartLspServer { server_uri, server_args, options, document_selector }`** | Хост поднимает **поток**, в нём `LspClient::start(...)` — процесс, `Content-Length`-обрамление, вся LSP-механика (`psp.rs:993-1023`) |
| `SendLspRequest { id, method, params }` | Плагин посылает запрос **в сервер, который поднял хост**, ответ приходит назад (`psp.rs:1048-1080`) |
| `SendLspNotification { id, method, params }` | То же для нотификаций (`psp.rs:1024-1047`) |
| `RegisterDebuggerType { debugger_type, program, args }` | То же для DAP (`psp.rs:983-992`) |

Вот это — **готовый ответ на задачу 1 в мире без потоков**. Плагин не держит
stdio. Он говорит «подними мне такой сервер» и дальше общается с ним через
хост, сообщениями. Хост решает и `Content-Length`, и падения, и перезапуск.

Плагин при этом **не мёртв между вызовами**: сервер шлёт
`publishDiagnostics`, хост маршрутизирует их плагину как входящую нотификацию.
То есть у плагина есть входящий поток событий из живущего процесса — ровно то,
чего хочет владелец, но без того, чтобы гость держал сокет.

Цена: хост обязан знать LSP. Для Lapce это нормально (он редактор). Для нас —
вопрос, и я к нему вернусь в выводах.

---

# Часть 4. VS Code — что на самом деле есть у расширений

Читал `references/vscode@7d0a3d70`.

## 4.1 Чего в API нет: HTTP

Грепом по `src/vscode-dts/vscode.d.ts` (21238 строк) **не находится ни одного
API «сделай запрос»**. Расширения ходят в сеть голым Node: `https`, `fetch`,
или npm-пакетом. Единственное место со словом http в новом API —
`McpHttpServerDefinition` (`vscode.d.ts:20472`), и это транспорт для
MCP-серверов, а не клиент.

Следствие, которое мы наблюдаем во всех расширениях: **прокси, сертификаты,
таймауты и ретраи каждый решает сам**, и решает по-разному. Это главный
источник багов «у меня за корпоративным прокси ничего не качается».

## 4.2 Чего нет: стриминг вывода процесса без терминала

Единственный стабильный механизм «процесс со своим выводом в UI» — это
`Pseudoterminal` (`vscode.d.ts:12611`):

```ts
onDidWrite: Event<string>;
onDidClose?: Event<void | number>;
open(initialDimensions: TerminalDimensions | undefined): void;
handleInput?(data: string): void;
```

Расширение реализует «терминал», сам решает, что в него писать, и сам читает
вывод процесса Node-средствами. А «подслушать вывод чужого терминала»
(`window.onDidWriteTerminalData`) осталось proposed навсегда, с прямой
формулировкой в исходнике:

> «This API is still proposed but we don't intent on promoting it to stable
> due to problems around performance»
> — `src/vscode-dts/vscode.proposed.terminalDataWriteEvent.d.ts:8-11`

Это прямо к нашей задаче 3.4 («последние 20 строк сессии агента») и 4.7. VS
Code посчитал, что гнать весь поток терминала в расширение слишком дорого.
Zellij и herdr решили иначе — но оба дают **хвост/снимок**, а не поток байт:
`get_pane_scrollback(pane_id, full)` у Zellij,
`PaneRead { lines, format, strip_ansi }` у herdr. Это важная подсказка по
форме API: не «поток вывода», а **«дай последние N строк» + событие
«изменилось»**.

## 4.3 Что есть и работает

| Возможность | API | Место |
|---|---|---|
| Секреты | `context.secrets: SecretStorage` — `get/store/delete/keys/onDidChange`, шифруется платформой, **не синхронизируется** между машинами | `vscode.d.ts:8464, 8640` |
| Аутентификация | `authentication.getSession(providerId, scopes, options)`; провайдер сам хранит токены, хост лишь показывает UI выбора аккаунта | `vscode.d.ts:18114-18150, 18049` |
| Состояние | `globalState`/`workspaceState` (`Memento`: `get/update/keys`), `globalStorageUri`/`storageUri` — папки для файлов, `logUri` | `vscode.d.ts:8420-8585` |
| Прогресс + отмена | `window.withProgress(options, (progress, token) => ...)`, `CancellationToken.onCancellationRequested` | `vscode.d.ts:11622, 1659` |
| Вотчер | `workspace.createFileSystemWatcher(glob, ignoreCreate?, ignoreChange?, ignoreDelete?)` | `vscode.d.ts:14079` |
| Браузер | `env.openExternal(uri)`, `env.asExternalUri(uri)` (пробрасывает порт для remote — нам понадобится, если демон удалённый) | `vscode.d.ts:10872, 10927` |
| Настройки | `workspace.getConfiguration(section, scope)`, `onDidChangeConfiguration` | `vscode.d.ts:14488-14493` |

## 4.4 Модель процесса и надзор — поучительно

- **Один процесс на все расширения** по умолчанию. Разнести можно только
  через proposed `extensionAffinity` (`extensionsRegistry.ts:485-486`); без
  него VS Code просто пишет warning и игнорирует.
- Порог «не отвечает» — **3 секунды без ack на RPC**
  (`rpcProtocol.ts:102-119`, `UNRESPONSIVE_TIME = 3 * 1000`).
- И дальше **никто никого не убивает**. Включается автопрофилировщик
  (`extensionsAutoProfiler.ts:76-129`), ждёт 5 секунд, и если одно расширение
  съело ≥95% времени и ≥5 секунд CPU (`:212`) — показывает человеку
  уведомление «вот это расширение тормозит». Убить/отключить решает человек.
- Grace-time на остановку — 6 секунд (`extensionHostStarter.ts:12`).

То есть у самого большого расширяемого редактора в мире надзор — это
**«померь, покажи человеку, ничего не трогай»**. Наши «3 падения — плагин
выключен» и «эпоха на 1 с» строже, чем у VS Code.

## 4.5 Задачи VS Code (к нашей задаче 4)

- `dependsOn` + `dependsOrder: 'parallel' | 'sequence'`
  (`tasks.ts:509-512`, `jsonSchema_v2.ts:99-108`), причём в документации
  схемы прямо написано «Note that this property is not recursive».
- Исполнение (`terminalTaskSystem.ts:523-596`): при `sequence` —
  `await taskResult` на каждой итерации и `break` при `exitCode != 0`; при
  `parallel` — всё стартует и собирается `Promise.all`. Настоящего DAG
  (топологическая сортировка, «перезапустить упавшие») нет — есть только
  обнаружение цикла (`_showDependencyCycleMessage`, `:515-520`).
- Вывод **всегда** в терминал, даже для `CustomExecution`: он оборачивается в
  `IShellLaunchConfig { customPtyImplementation: ... }`
  (`terminalTaskSystem.ts:1519-1560`).
- `RunOptions`: `reevaluateOnRerun, runOn, instanceLimit, instancePolicy`
  (`tasks.ts:600-604`).

## 4.6 Как встроенные расширения ведут LSP

- css/html/json: `vscode-languageclient`, `ServerOptions { module, transport:
  TransportKind.ipc }` (`extensions/css-language-features/client/src/node/cssClientMain.ts:24-31`).
  Процесс форкает библиотека, не хост и не код расширения.
- TypeScript: своё всё. `child_process.spawn`/`fork` руками,
  транспорт выбирается динамически — ipc, если tsserver ≥ 4.6, иначе stdio
  (`extensions/typescript-language-features/src/tsServer/serverProcess.electron.ts:343-380`).

Важная деталь: **никто из них не использует stdio с `Content-Length`, все
используют Node IPC**, где обрамление уже сделано за них. То есть «плагин сам
делает `Content-Length`» — это не норма даже там, где всё разрешено.

## 4.7 Скачивание бинарников встроенными расширениями

Полного цикла «скачать → проверить → распаковать → chmod» в дереве
`extensions/` нашёлся ровно один, и тот в dev-расширении
`vscode-test-resolver`:

```ts
// extensions/vscode-test-resolver/src/download.ts
https.get(requestOptions, res => { ... res.headers.location ... });   // :34 — редиректы руками
res.pipe(fs.createWriteStream(archivePath));                           // :52-58
cp.spawnSync('unzip', [vscodeArchivePath, '-d', tempDir]);             // :89
cp.spawnSync('tar', ['-xzf', ..., '--strip-components', '1']);         // :96
```

Ни прогресса через `withProgress`, ни проверки sha256 — вообще нет. Голый
`https`, редиректы руками, распаковка внешними бинарями `tar`/`unzip`/
PowerShell.

Показательный контраст: сам VS Code для того, что он докачивает при сборке,
sha256 проверяет (`product.json:39-44`), а расширениям такого механизма не
дал — и расширения его не делают.

**Вывод по задаче 1.1:** наш `molf:download(url, dest, unpack, sha256?)` —
это то, чего в VS Code не хватало настолько, что там просто перестали
проверять хеши. Zed это понял и дал `download-file` с распаковкой
(`extension.wit:57`) плюс `digest` в ассете релиза (`github.wit:1-18`).

---

# Часть 5. Оркестрация агентов — Orca и herdr

Читали оба локально (`references/orca`, `references/herdr`).

## 5.1 Как вообще узнают, что агент «ждёт»

Три канала, в порядке доверия:

1. **Хуки самого агента** — главный. Orca:
   `src/shared/agent-status-types.ts:1-3` — «status comes from hooks (Claude,
   Codex, etc.) — never inferred from terminal titles». Loopback HTTP-сервер
   принимает настоящие `PreToolUse`/`PostToolUse`/`Stop`/`TeammateIdle`.
   Закрытый набор состояний: `['working','blocked','waiting','done']`
   (`agent-status-types.ts:23`).
2. **Структурная последовательность прямо в потоке PTY.** Orca парсит
   `\x1b]9999;<json>\x07` (`src/shared/agent-status-osc.ts:4-89`) — агент
   печатает свой статус escape-последовательностью, терминал её не показывает.
   Красивый трюк: канал данных внутри канала текста, работает везде, где
   работает PTY.
3. **Regex по хвосту экрана** — fallback. herdr сделал из этого
   декларативный движок: `src/detect/manifests/{claude,codex,muse}.toml`,
   правила с приоритетом и областью поиска
   (`bottom_non_empty_lines(12)`, `osc_title`, `after_last_horizontal_rule`):
   ```toml
   # claude.toml:16-25
   id = "live_turn_working"
   region = "bottom_non_empty_lines(12)"
   any = [ { line_regex = ['^\s*[⏸⏵].*esc to interrupt(?:\s|·|$)'] }, ... ]
   ```
   И честная эмпирика в `muse.toml:1-26`: правило «заблокирован» требует
   **двух** со-встречающихся фраз, потому что модель может процитировать одну
   из них в обычном тексте ответа.

Отдельно — оба независимо пришли к «устаревший статус не считается»:
Orca `AGENT_STATUS_STALE_AFTER_MS = 30 мин` и флаг `restoredUnconfirmed: true`
на всё, что поднято с диска без свежего подтверждения
(`agent-status-types.ts:159-162, 246-262`).

**Прямой вывод к задаче 3.3.** Наш фасад сессий уже обещает события агента
`started/waiting/done`. Судя по обоим, это правильно — но источник должен
быть хук, а не наш разбор экрана, и у события должна быть метка свежести.

## 5.2 herdr: «ждать» как отдельный примитив хоста

Самая полезная находка. У herdr в JSON-RPC API демона (`src/api/schema.rs`)
есть не только «прочитай» и «отправь», но и **готовые ожидания**:

```rust
// src/api/schema/agents.rs:176-181
AgentPromptParams { target, text, wait: Option<AgentPromptWaitOptions { until: Vec<AgentStatus>, timeout_ms }> }
// src/api/schema/agents.rs:26-32
AgentWaitParams { target, until: Vec<AgentStatus>, timeout_ms }
// src/api/wait.rs:22-90
PaneWaitForOutput — ждать regex/подстроку на хвосте с таймаутом
```

То есть вместо «дайте плагину общий async, чтобы он сам ждал» хост даёт
**конкретные ожидания с таймаутом**: «отправь промпт и жди, пока статус не
станет Idle или Done, но не дольше N». Одна операция, один результат, отмена
по таймауту встроена.

Это важная идея для нас: список *осмысленных ожиданий* короткий, и каждое из
них лучше общего механизма — потому что у каждого есть естественный таймаут,
естественная отмена и естественная точка «плагин снова жив».

## 5.3 Формы плагина: два полюса

- **Orca** — строгий capability-gating, плагин в песочнице. Список прав v0:
  `workspace:read, terminal:send, notifications:show, storage, secrets,
  events:subscribe, settings:own` (`src/shared/plugins/plugin-capabilities.ts:15-23`),
  причём `net:fetch` и `process:exec` отложены «на потом». Хостовый API
  плагина (`src/main/plugins/plugin-host-service-bindings.ts:31-86`) —
  `resolveActiveWorktreeContext`, `listWorktreeTerminals`, `sendTerminalText`,
  `dispatchPluginNotification`, KV. **Прочитать хвост терминала, создать
  worktree или запустить процесс плагин Orca не может.** То есть наш
  оркестратор из задачи 3 на плагин-API Orca сегодня **не пишется** — его
  пришлось бы писать на CLI.
- **herdr** — противоположность: плагин это внешний процесс, которому в
  окружение кладут `HERDR_SOCKET_PATH` и `HERDR_BIN_PATH`
  (`src/app/api/plugins/runtime.rs:16-160`), и он ходит в **тот же полный
  JSON-RPC API, что и обычный клиент** (~90 методов). Никакой песочницы;
  ограничения — `MAX_PLUGIN_COMMANDS_IN_FLIGHT = 32` и 64 КБ на stdout.
  UI плагина — это TUI-программа в панели (`src/app/api/plugins/panes.rs:9-40`).

Ни один из двух не даёт одновременно и песочницу, и полный набор примитивов.
Это и есть та развилка, которую нам надо пройти осознанно.

## 5.4 Worktree — одинаково у всех

`git worktree add [-b branch] <path> [<base>]`, `git worktree remove [--force]`
(Orca `src/main/git/worktree.ts:990-1030, 1202-1239`; herdr
`src/worktree.rs:158-265`). Ничего хитрого — обычный короткий процесс.
Показательно: **ни у Orca, ни у herdr в коде нет команды merge** — «принять»
у Orca это push + PR через API, а у herdr это вообще забота плагина.

## 5.5 Как переживают рестарт

- Orca: PTY живут в **отдельном detached-демоне**, который переживает
  перезапуск `orcad`; при старте новый `orcad` «адоптирует» уже отвечающий
  демон, а не поднимает новый
  (`docs/reference/orcad-operations.md:111-117`).
- herdr: два разных механизма. Для контролируемого апгрейда — **передача
  файловых дескрипторов PTY по unix-сокету через `SCM_RIGHTS`**
  (`src/server/handoff.rs:176-183, 384-450`): процессы не убиваются, они
  переезжают. Для холодного старта — снапшот JSON
  (`src/persist/snapshot.rs:16-121`) плюс `agent_resume.rs`: агент
  перезапускается с **его собственным** `--resume <session-id>`, который
  получен из хук-интеграции. Не PID, не поиск в `ps`, а идентификатор сессии
  самого агента.

**К задаче 3.2** («после старта плагин находит свои сессии по метке/имени»):
оба продукта это делают, но опираются на **устойчивый ключ, выданный не
плагином, а агентом/хостом**. Нам это значит: у сессии должна быть
переживающая рестарт метка от хоста (`session.label` или произвольные
key-value), по которой плагин находит своё. Искать по имени — хрупко.

## 5.6 Что делают остальные

- **Claude Code agent teams** — параллельные агенты показываются через
  **tmux/iTerm2**, то есть Anthropic сам мультиплексирует PTY, а не изобретает
  свой рантайм; координация — общий task-list с файловой блокировкой и
  почтовые ящики `~/.claude/teams/{team}/inboxes/{agent}.json`; есть хуки
  `TeammateIdle`, `TaskCreated`, `TaskCompleted`
  ([docs](https://code.claude.com/docs/en/agent-teams)).
  Headless даёт `--output-format stream-json` и `--resume <session-id>`
  ([docs](https://code.claude.com/docs/en/headless)).
- **aider `--watch-files`** — следит за всеми файлами репозитория и реагирует
  на однострочные комментарии, оканчивающиеся на `AI!`/`AI?`
  ([docs](https://aider.chat/docs/usage/watch.html)). Механизм триггера —
  файловый вотчер плюс парсинг комментариев; ограничение честно
  задокументировано: только однострочные комментарии.
- **claude-squad** (Go, TUI) — **tmux** на сессию агента плюс git worktree на
  задачу ([repo](https://github.com/smtg-ai/claude-squad)). Плагинов нет,
  расширяемость — флаг `-p "<любая команда>"`.
- **Vibe Kanban** — локальный веб-сервер плюс браузерный UI, 10+ агентов,
  автоуправление worktree (`DISABLE_WORKTREE_CLEANUP`)
  ([repo](https://github.com/BloopAI/vibe-kanban)). Плагин-API нет.
- **Conductor** — единственный со сторонним API: REST `api.conductor.build/v0`,
  MCP-сервер, «Routines» по webhook; подписки на события нет, только
  polling + webhook ([docs](https://conductor.build/docs/api)).
- **Crystal** — депрекейтнут в феврале 2026 в пользу Nimbalyst.

Сквозной вывод: **никто из «параллельных агентов» не имеет плагин-API вовсе**,
кроме Conductor (и то это REST снаружи, а не плагин внутри). То есть задача 3
— это территория, где прецедента-образца нет, и мы вольны придумать своё;
зато есть готовые примитивы у herdr, на которые стоит смотреть.

---

# Часть 6. Nushell — как дать потоки, не давая сокетов

Исходники протокола плагинов Nushell лежали в `scratchpad/nu/proto.rs`.
Плагин Nushell — отдельный **процесс**, говорящий с движком по MsgPack/JSON
через stdin/stdout. Нас интересует не это, а **форма протокола**: они решили
ту самую задачу, которая у нас открыта — как передать поток через
сообщения, без сокетов и без общего `poll`.

```rust
// scratchpad/nu/proto.rs:409-420
pub enum StreamMessage {
    /// Append data to the stream. Sent by the stream producer.
    Data(StreamId, StreamData),
    /// End of stream. Sent by the stream producer.
    End(StreamId),
    /// Notify that the read end of the stream has closed, and further messages should not be
    /// sent. Sent by the stream consumer.
    Drop(StreamId),
    /// Acknowledge that a message has been consumed. This is used to implement flow control by
    /// the stream producer. Sent by the stream consumer.
    Ack(StreamId),
}
```

Четыре сообщения. `Data` — кусок. `End` — конец. `Drop` — **потребитель
отписался** (это отмена). `Ack` — **обратное давление**: производитель не
шлёт дальше, пока не подтвердили.

И второе — обратные вызовы плагина в движок во время работы:

```rust
// scratchpad/nu/proto.rs:577-622 (сокращённо)
pub enum EngineCall<D> {
    GetConfig, GetPluginConfig, GetEnvVar(String), GetEnvVars, GetCurrentDir,
    AddEnvVar(String, Value), GetHelp,
    EnterForeground, LeaveForeground,     // «пусти меня в терминал поговорить с человеком»
    GetSpanContents(Span),
    EvalClosure { closure, positional, input: D, redirect_stdout, redirect_stderr },
    FindDecl(String), CallDecl { decl_id, call, ... },
}
```

`GetPluginConfig` — это ровно наш `plugins.<id>.*`. `EnterForeground` —
красивый примитив, которого у нас нет: плагин просит перевести себя в
передний план терминала на время интерактива.

**Почему это важно для нас.** Наш открытый вопрос №1 («как плагин ждёт»)
частично не про ожидание, а про **поток**. Если поток описан четырьмя
сообщениями с `Ack`/`Drop`, то «плагину нужны сокеты» превращается в
«плагину нужен идентификатор потока и четыре сообщения». Ни реактора, ни
`poll`, ни `wasi:io` — то же самое, чем мы уже гоняем события интерфейса.

---

# Часть 7. Zellij и Lapce: один импорт вместо WIT-мира

Отдельно стоит зафиксировать, потому что это касается не возможностей, а
цены сопровождения.

| | Zed | Zellij | Lapce |
|---|---|---|---|
| ABI | WIT, ~40 функций, ресурсы, типы | **1 функция** `host_run_plugin_command` | **1 функция** `host_handle_rpc` |
| Полезная нагрузка | типы component model | protobuf через stdin/stdout | JSON-RPC через stdin/stdout |
| Версионирование | параллельные миры `since_v0_1_0` … `since_v0_8_0`, каждый со своими биндингами (`crates/extension_host/src/wasm_host/wit/`) | номера полей protobuf, `reserved 43;` (`event.proto:11`) | версия в `plugin_version()` |
| Цена | типобезопасность, ресурсы, потоки — всё честное | нет типов на границе, нет ресурсов, нет потоков | то же |

Zed платит за типы тем, что тащит **восемь параллельных версий мира**. Мы
идём по его пути (D4), и это, я думаю, правильно — но стоит понимать, что
цена версионирования у нас будет как у Zed, а не как у Zellij.

---

# Часть 8. «Мёртв между вызовами» — что это значит на практике

Владелец не хочет, чтобы плагин был мёртв между вызовами. Полезно развести
два разных смысла, которые в этой фразе слиплись, потому что у реальных
продуктов они разведены.

**Смысл 1: сохраняется ли состояние в памяти?** У всех сохраняется.
У Zed это поля структуры расширения внутри живого `Store`
(`extensions/proto/src/language_servers/protols.rs`: `cached_binary_path`),
у Zellij — `thread_local! { static STATE: RefCell<$t> }` в макросе
`register_plugin!` (`zellij-tile/src/lib.rs:104-107`). Умирает только при
перезагрузке плагина.

**Смысл 2: происходит ли что-то, пока хост плагина не зовёт?** Вот здесь
разница принципиальная:

| | Своя нить исполнения | Кто «оживляет» плагин |
|---|---|---|
| **Zed** | нет | только хост, когда ему самому что-то нужно (открыли файл нужного языка). Расширение не может попросить себя разбудить: в WIT нет ни таймера, ни подписки |
| **Zellij** | нет | **сам плагин**: `set_timeout(secs)` → `Timer`, `run_command` → `RunCommandResult`, `web_request` → `WebRequestResult`, `watch_filesystem()` → `FileSystem*`, воркер → `CustomMessage`, `zellij pipe` снаружи → `pipe()` |
| **Lapce** | нет | хост маршрутизирует плагину входящие сообщения от LSP-сервера, который хост держит |
| **herdr** | **да** — плагин это процесс | сам, и ещё хост вызывает его на события (`on: PaneAgentStatusChanged`) |
| **Emacs / Neovim** | **да** — плагин это код в общем процессе | сам, таймерами и колбэками процессов |

Смотреть надо на строчку Zellij. У плагина Zellij **нет своего потока и нет
права ждать**, но он совершенно не мёртв: он сам заказывает себе будильники.
Плагин Zellij, который раз в секунду опрашивает REST и рисует, пишется так:

```rust
fn load(&mut self, _: BTreeMap<String, String>) {
    subscribe(&[EventType::Timer, EventType::WebRequestResult]);
    set_timeout(1.0);
}
fn update(&mut self, event: Event) -> bool {
    match event {
        Event::Timer(_) => { web_request(self.url.clone(), HttpVerb::Get, hdrs, vec![], ctx); false }
        Event::WebRequestResult(status, _h, body, _ctx) => { self.data = parse(body); true }
        _ => false,
    }
}
```

Никакого `await`, никакого рантайма, никакого блокирования. И **это ровно то,
что у нас сегодня есть** — `control.wake-after(ms)` (PL27) плюс события.

То есть спор «мёртв ли плагин» — не про механику ожидания. Он про то,
**насколько крупные куски работы хост умеет делать сам**. Если хост умеет
только «запусти процесс на 30 секунд и отдай мегабайт», то жизни у плагина и
правда нет: между будильниками он ничего не может. Если хост умеет
«скачай 200 МБ с прогрессом», «держи мне сервер и шли его сообщения»,
«следи за каталогом», «дай хвост экрана сессии» — то плагин с одними лишь
событиями делает все пять задач.

Именно поэтому мой вывод из чтения чужого кода получается не «дайте гостю
ждать», а **«дайте хосту уметь больше, а гостю — больше поводов проснуться»**.
Это не отменяет вопроса про `await` в SDK (он про удобство записи, и его
надо решать отдельно) — но снимает с него ответственность за то, может ли
плагин вообще делать сложные вещи.

---

# Часть 9. Мелочи, которые убирают половину работы

## 9.1 Не парсить `justfile` и `mise.toml` — спросить у инструмента

Задача 4.1 требует «парсит рецепты и зависимости». Это не нужно:

- **`just --dump --dump-format json`** сериализует **весь скомпилированный
  justfile** — рецепты, зависимости, параметры, атрибуты, алиасы, группы,
  настройки. Реализация — `serde_json::to_writer(stdout, &compilation.justfile)`
  (`src/dump_format.rs` в casey/just). `just --summary` — только имена в одну
  строку, `just --list` — человекочитаемо.
- **`mise tasks ls --json`** и **`mise tasks info <task> --json`** —
  «the full structured task definition»; граф отдельно: `mise tasks deps`
  (с `--dot`), `mise tasks graph --json`
  ([mise.jdx.dev/tasks](https://mise.jdx.dev/tasks/)).

То есть «обнаружение» для двух из четырёх источников — это один короткий
процесс и `serde_json`. Свой парсер нужен только для `Makefile` (там его нет)
и `package.json` (там это тривиально).

Попутно: **mise уже решил вопрос параллельного запуска по графу**, и решил
скромно — `depends` запускаются параллельно между собой, топологический
порядок держится только относительно родителя; `mise run` по умолчанию до 4
одновременных, `--jobs`/`MISE_JOBS`; `--dry-run` печатает порядок не запуская.
VS Code решил ещё скромнее (`parallel`/`sequence`, без рекурсии,
`jsonSchema_v2.ts:99-108`), Zed — вообще отказался
(`crates/task/src/vscode_format.rs:94-100`).

Вывод к 4.3: настоящий DAG с «перезапустить упавшие» **не сделал никто** из
редакторов. Это фича уровня раннера (`just`, `mise`, `make`), и плагину
разумнее её делегировать, а не воспроизводить.

## 9.2 gh-dash — как делают панель PR в терминале

[gh-dash](https://github.com/dlvhdr/gh-dash) — TUI на Go/Bubble Tea.

- **API напрямую, не `gh api`.** GraphQL через `go-gh/v2/pkg/api`
  (`internal/data/prapi.go`: `client.Query("SearchPullRequests", ...)` с
  `search(type: ISSUE, first: $limit, after: $endCursor, query: $query)`).
  REST только там, где GraphQL нет (`internal/data/notificationapi.go`).
  Единственный shell-out во всём проекте — лейблы:
  `gh label list -R <repo> --json name,description,color --limit 300`
  (`internal/data/labelapi.go`).
- **Авторизации нет вовсе.** `gh.DefaultGraphQLClient()` читает то же
  хранилище, что и `gh` CLI (`GH_TOKEN`/`GITHUB_TOKEN`/`~/.config/gh/hosts.yml`).
  То есть gh-dash **не реализует device flow** — он паразитирует на `gh`.
  Цена честная: [issue #551](https://github.com/dlvhdr/gh-dash/issues/551) —
  в сессии kitty без унаследованного окружения токен не находится.
- **Фон** — `tea.Tick` с интервалами из конфига
  (`RefetchIntervalMinutes` = 30, `PrsRefetchIntervalSeconds` = 60,
  `BranchesRefetchIntervalSeconds` = 30), `internal/tui/ui.go`.
- **Поиск — не локальный**: поле редактирует GitHub search query секции
  (`is:pr author:@me`), запрос уходит на сервер.
- Больное: [#342](https://github.com/dlvhdr/gh-dash/issues/342) /
  [#367](https://github.com/dlvhdr/gh-dash/issues/367) — GraphQL валится с
  «requests up to 506,650 possible nodes which exceeds the maximum limit of
  500,000», потому что на каждый PR тянут comments/reviews/commits/files.

**Два вывода к задаче 2.** Первый: **device flow может не понадобиться** —
если на машине есть `gh`, токен уже есть, и `gh auth token` его отдаёт одним
коротким процессом. Это снимает с плагина и опрос токен-эндпоинта, и
хранение секрета, и `open-url`. Второй: пагинация и ETag — это меньшая из
проблем; настоящая проблема GitHub GraphQL — **сложность запроса**, и её
решают, разбивая запрос, а не ретраями.

## 9.3 Task Explorer — чужой опыт про «дублирующиеся провайдеры»

[Task Explorer](https://marketplace.visualstudio.com/items?itemName=spmeesseman.vscode-taskexplorer)
добавляет дерево обнаружения для npm/Maven/Gradle/Ant/Make/Webpack/Gulp/Grunt/
ESLint/TS/Python/Ruby/Node/Bash/Batch/PowerShell/CMake/NSIS/Laravel. Важны две
вещи из его README:

1. Он **заменил встроенные провайдеры VS Code своими**, потому что встроенный
   npm-провайдер давал «random significant lag» (1 запуск из 2–3), а свой —
   «~20-25x faster».
2. И поэтому README требует выключить `npm.autoDetect`, `gradle.autoDetect`,
   `grunt.autoDetect`, `gulp.autoDetect` — иначе задачи дублируются.

К нашему дизайну: если у нас будет и своё обнаружение задач в ядре, и
плагины, которые обнаруживают то же самое, **мы получим ту же проблему
дублей**. Значит либо обнаружение целиком отдать плагинам, либо ядру дать
способ сказать «этот источник уже мой».

## 9.4 Helix — «плагинов нет, и это позиция»

- LSP настраивается декларативно, безо всякого плагина:
  ```toml
  [language-server.rust-analyzer]
  command = "rust-analyzer"
  [language-server.rust-analyzer.config]
  inlayHints.bindingModeHints.enable = false
  ```
  ([docs.helix-editor.com/languages.html](https://docs.helix-editor.com/languages.html))
- Плагинная система на Steel (Scheme) —
  [PR #8675](https://github.com/helix-editor/helix/pull/8675) — на 2026-09-13
  **всё ещё открыт**: `merged: false`, ветка `steel-event-system`, лейблы
  `S-experimental`/`S-waiting-on-pr`, 73 файла, +19486/−821, 491 коммит, 336
  комментариев. Три года в разработке и не влит.

Полезное здесь не «Helix молодец», а вот что: **для задачи «дай мне LSP» одной
конфигурации хватает, если у ядра есть LSP-клиент.** Плагин нужен ровно для
одного — *автоустановки сервера*. Это стоит держать в голове, когда мы будем
решать, класть ли LSP-клиент в ядро.

Второе: асинхронность в предложенном API Steel «работает, потому что Steel
интегрирован с tokio редактора, но сахара нет — колбэк собирается вручную».
Ровно наша развилка, и у них она тоже не разрешена.

## 9.5 График в словаре UI (задача 5.5) стоит дёшево

Задача 5 просит sparkline/bars для CPU и памяти, а `models.md` пишет
«графиков нет». Цена добавления мала: в `references/gpui-component/crates/ui/src/chart/`
уже лежат `area_chart.rs`, `bar_chart.rs`, `line_chart.rs`,
`candlestick_chart.rs`, `pie_chart.rs`, `radar_chart.rs`, `sankey_chart.rs`,
плюс отдельный модуль `plot/`. То есть хост умеет рисовать графики уже
сейчас, и узел `chart { kind: line | bars, series: list<f32>, ... }` — это
работа по описанию данных, а не по отрисовке.

Как делают другие: VS Code Docker рисует метрики **в webview графической
библиотекой** (то есть плагин приносит свой рендерер — нам это закрыто),
lazydocker рисует ASCII-графики сам в терминале. Наш вариант — узел в
словаре — строго проще обоих, потому что у нас уже есть рисующий хост.

---

# Часть 10. (б) Минимальный набор возможностей хоста по опыту реальных плагинов

Ниже — то, что получается, если взять пять задач и вычеркнуть всё, что хоть
кто-то из реальных продуктов сумел обойти. Каждая строка имеет прецедент.

## 10.1 Ядро набора — восемь возможностей

| # | Возможность | Форма (по прецеденту) | Кто уже так сделал |
|---|---|---|---|
| 1 | **Короткий процесс** | `run(command, args, cwd, env, stdin?, timeout) -> { code, stdout, stderr, truncated }` | Zed `run-command` (`process.wit:1-28`), Zellij `run_command`, Lapce `ExecuteProcess`, наш PL26 |
| 2 | **HTTP-запрос** | `request(method, url, headers, body, timeout) -> response`, тело целиком | Zed `fetch` (`http-client.wit:55`), Zellij `web_request`, наш PL29 |
| 3 | **Потоковое чтение ответа** | ресурс с `next-chunk() -> option<bytes>`, блокирующий | **Zed `fetch-stream`** (`http-client.wit:57-66`) — и это единственный найденный прецедент потока в wasm-плагине |
| 4 | **Скачать файл на диск** | `download(url, dest, unpack: none\|gzip\|tar-gz\|zip, sha256?)`, байты мимо памяти гостя; отдельно `make-executable(path)` | **Zed `download-file` + `make-file-executable`** (`extension.wit:57,62`) |
| 5 | **Долгий процесс: стартовать, кормить, читать, убить** | либо ресурс с потоками, либо «процесс = сессия», либо специализированный `start-lsp` | Lapce `StartLspServer`+`SendLspRequest` (`psp.rs:993-1080`); Zellij — через панель терминала; VS Code — только `Pseudoterminal` |
| 6 | **Будильник** | `wake-after(ms)` → событие | Zellij `set_timeout` (`shim.rs:811`), наш `control.wake-after` |
| 7 | **Файловый вотчер** | `watch(path, globs)` → события, дебаунс у хоста | Zellij `watch_filesystem()` + `notify_debouncer_full`, дебаунс 400 мс (`watch_filesystem.rs:15`); VS Code `createFileSystemWatcher` |
| 8 | **Секреты** | `secrets.get/set(key)` | VS Code `SecretStorage` (`vscode.d.ts:8640`), Orca capability `secrets` |

Плюс то, что у нас уже есть и подтверждается: папка данных на диске
(preopen — Zed, Zellij `/data`), настройки с событием изменения
(Zellij `PluginConfigurationChanged`, Nushell `GetPluginConfig`), команды с
клавишами, уведомления, фасад сессий.

## 10.2 Что в нашем предполагаемом наборе (`models.md`) выглядит **лишним**

| Импорт из `models.md` | Почему лишний |
|---|---|
| **`wasi:sockets` (TCP/UDP)** | Ни один из семи изученных хостов не даёт плагину сырой сокет. Ни Zed, ни Zellij, ни Lapce, ни Orca (там `net:fetch` даже отложен), ни VS Code (там нет вообще ничего, и расширения берут Node). Единственный сценарий из пяти задач, который просит сокет — docker.sock, — и он **всё равно не решается** через `wasi:sockets`: в WASI 0.2 нет AF_UNIX. Мы заплатим за право, которое не закроет свою единственную задачу |
| **`wasi:http` целиком (p2, outgoing-handler)** | Он даёт больше, чем нужно, и меньше, чем нужно одновременно: потоковое тело есть, но нет `dest-path` (значит 200 МБ пойдут через 64 МБ памяти гостя), нет прогресса, нет `sha256`. Zed, имея полный доступ к хостовому HTTP, **всё равно** сделал отдельный `download-file` — потому что именно скачивание через гостя не работает |
| **`wasi:io/poll` как часть контракта** | Нужен только «модели 2» (гость со своим реактором). Ни один прецедент так не делает. Zed решил ту же задачу блокирующим `next-chunk()` без всякого poll |
| **`molf:ui.publish(view, snapshot)` (гость толкает снимок)** | Zellij, который ближе всех, делает наоборот: `update` возвращает `bool` «надо ли перерисовать», и хост зовёт `render` (`wasm_bridge.rs:2151-2172`). Это дешевле: коалесинг бесплатный, и хост не рисует то, что никто не смотрит |
| **`molf:commands.register` динамически** | Прецедентов нет: и Zed, и Zellij, и VS Code берут команды из манифеста. Задача 4.1 («горячие клавиши на избранное») решается настройкой `plugins.runner.favorites` + N заранее объявленных слотов команд — уродливо, но без динамики |

## 10.3 Чего в `models.md` **нет**, а по опыту нужно

| Чего нет | Кто показал, что нужно | Форма |
|---|---|---|
| **Хвост экрана сессии** | задачи 3.4, 4.7; herdr `PaneRead { lines, format, strip_ansi }` (`src/api/schema.rs`), Zellij `get_pane_scrollback` + событие `PaneRenderReport`; VS Code отказался от потока байт по причине производительности (`vscode.proposed.terminalDataWriteEvent.d.ts:8-11`) | `sessions.screen-tail(session, lines) -> list<string>` **плюс событие «изменилось»**, а не поток байт. Строки уже без ANSI — тогда свой SGR-парсер не нужен (задача 4.2) |
| **Ожидание с условием** | herdr `AgentWaitParams { until: Vec<AgentStatus>, timeout_ms }`, `PaneWaitForOutput` (regex + таймаут), `AgentPrompt { wait }` (`src/api/schema/agents.rs:26-32, 176-181`) | операция «жди, пока статус сессии не станет X, максимум N мс» — с владельцем и отменой, как процесс |
| **Метка сессии, переживающая рестарт** | задача 3.2; Orca ключует `paneKey = ${tabId}:${leafId}`, herdr резюмирует по **session id самого агента** (`src/agent_resume.rs`) | `sessions.create(..., tags: list<tuple<string,string>>)` и `sessions.list(filter: tags)` — плагин находит своё, не угадывая по имени |
| **Сигнал в сессию** | задача 3.6 (Ctrl-C, потом kill); у Orca в плагин-API этого нет, и это отмечено как дыра | `sessions.send-signal(session, sigint \| sigterm \| sigkill)` |
| **Прогресс операции внутрь гостя** | задача 1.1 (прогресс скачивания на панели). У Zed этого нет — только `downloading \| checking-for-update \| failed` без процентов (`extension.wit:34-44`). У VS Code `withProgress` есть, но это UI хоста, а не данные плагину | событие `operation-progress { operation, done, total? }` — плагин сам решает, как показать |
| **Узел `chart`** | задача 5.5; в `gpui-component/crates/ui/src/chart/` уже семь видов графиков | `chart { kind, series, window }` |
| **Отмена конкретной операции по идентификатору** | задачи 1.6 (отмена скачивания), 2.2 (отмена всех висящих запросов) | `operations.cancel(operation-id)`; у Zellij и Zed этого нет вовсе, и это их известная дыра |

## 10.4 Про задачу 5 (Docker) отдельно, потому что она самая честная

Из пяти задач Docker — единственная, где **все** изученные продукты выбрали
одно и то же: **не разговаривать с сокетом из плагина**.

- Docker Engine API по unix-сокету — это HTTP поверх AF_UNIX, chunked-ответы,
  живущие часами (`/events`, `/logs?follow=1`, `/stats?stream=1`), плюс
  собственный мультиплексированный формат с 8-байтным заголовком.
- В WASI 0.2 AF_UNIX нет. Значит любой честный вариант — это либо **хостовый
  импорт «HTTP поверх указанного unix-сокета» с потоковым ответом**, либо
  **`docker` CLI процессом**.
- Цена CLI: `docker logs -f` и `docker events` — это долгие процессы с
  потоковым stdout, то есть возможность №5 из таблицы выше всё равно нужна.
  Плюс зависимость от наличия CLI и разбор его вывода. Зато бесплатно
  получаются контексты и `DOCKER_HOST`.
- Цена хостового импорта: мы сами реализуем HTTP-клиент поверх UDS и
  мультиплексирование логов — это код в демоне ради одного плагина.

Мой вывод: **`docker` CLI процессом**, и это не компромисс, а правильный
выбор — ровно потому, что `DOCKER_HOST`, контексты, TLS к удалённому демону и
совместимость с podman уже решены в CLI, и решены лучше, чем мы решим. А
возможность №5 (долгий процесс с потоковым выводом) нужна для задач 4 и 5
всё равно.

---

# Часть 11. Три тяжёлых расширения VS Code изнутри

## 11.1 rust-analyzer: **он больше не скачивает сервер**

Это главная новость по задаче 1, и она переворачивает её постановку.

Порядок поиска сервера в `getServer()`
([bootstrap.ts](https://github.com/rust-lang/rust-analyzer/blob/master/editors/code/src/bootstrap.ts)):

1. явный путь — `__RA_LSP_SERVER_DEBUG` или настройка `serverPath`;
2. если в проекте `rust-toolchain.toml` с компонентом `rust-analyzer` —
   **`rustup which rust-analyzer`** дочерним процессом;
3. иначе — **бинарник, лежащий внутри самого расширения**:
   `vscode.Uri.joinPath(context.extensionUri, "server", "rust-analyzer")`,
   проверка через `vscode.workspace.fs.stat`; отдельная ветка для NixOS с
   `patchelf`;
4. нет бандла под платформу — просто ошибка с инструкцией собрать самому.

Кода скачивания с GitHub Releases в `master` **нет вообще**. CI собирает
`npx vsce package --target <code-target>` на 8 платформ плюс отдельный
`rust-analyzer-no-server.vsix`
([release.yaml](https://github.com/rust-lang/rust-analyzer/blob/master/.github/workflows/release.yaml)).
Переход зафиксирован в changelog #109, 27 декабря 2021: «This is caused by a
change to bundle the server binary with the extension, instead of downloading
it on the first load»
([changelog-109](https://rust-analyzer.github.io/thisweek/2021/12/27/changelog-109.html)).
Цена перехода тоже известна: сломалась поддержка VSCodium/Open VSX, где
per-platform расширений нет.

А как выглядела боль, от которой уходили, видно в
[issue #11149](https://github.com/rust-lang/rust-analyzer/issues/11149):
«Rust-analyzer reports http error: Got response 407 when trying to fetch
release info» — корпоративный прокси.

**Что это значит для нас.** Эталонное расширение, на которое ссылается
задача 1, **решило задачу 1.1 отказом от неё**: артефакт плагина стал
платформенным и несёт бинарник. У нас плагин — один `.wasm`, то есть
платформенных вариантов у него нет по построению, и этот путь нам закрыт.
Но из него следует полезное: **«скачать» — это не главная часть задачи 1,
это та часть, которую все стараются убрать.** А остаётся — «найти уже
установленный»: `worktree.which()` у Zed, `rustup which` у rust-analyzer,
`$PATH` у всех. Значит импорт `which(binary) -> option<path>` полезнее, чем
кажется.

**Транспорт и надзор.** `ctx.ts`, `getOrCreateClient()`:
```ts
const run: lc.Executable = { command: this._serverPath, options: { env: newEnv } };
const serverOptions = { run, debug: run };
```
`TransportKind` не задан — дефолтный stdio из `vscode-languageclient/node`.
Своей логики рестарта/backoff **нет вообще**: ни `onDidChangeState`, ни
`State.Stopped`. Всё отдано дефолтному `ErrorHandler` библиотеки — «5
рестартов за 3 минуты, дальше не перезапускать» (текст дословно виден в
[vscode-rust#890](https://github.com/rust-lang/vscode-rust/issues/890)).
Здоровье показывается не попапами, а кастомной LSP-нотификацией
`rust-analyzer/serverStatus` (`health: ok|warning|error|stopped`) в
статус-баре со ссылкой «Restart server».

Больное: [#21302](https://github.com/rust-lang/rust-analyzer/issues/21302)
«Huge memory usage» (2,5 ГБ на минимальном проекте),
[#13164](https://github.com/rust-lang/rust-analyzer/issues/13164) «Server
hangs at 100% CPU load, stays as background process»,
[#16799](https://github.com/rust-lang/rust-analyzer/issues/16799) «keeps
crashing» (`thread 'Worker' has overflowed its stack`).

Обратите внимание на #13164: **сервер остаётся висеть фоновым процессом**.
К нашему PL26 «процесс умирает с владельцем» — это ровно тот случай, ради
которого владелец нужен.

## 11.2 GitHub Pull Requests — что на самом деле нужно для задачи 2

[microsoft/vscode-pull-request-github](https://github.com/microsoft/vscode-pull-request-github)

- **Авторизации в расширении нет.** `src/github/credentials.ts` —
  `vscode.authentication.getSession(providerId, scopes, options)`. Токен
  расширение **не хранит**: `context.secrets`/`SecretStorage` в коде не
  используется вовсе; в `globalState` лежит только кэш последнего набора
  scopes (`LAST_USED_SCOPES_GITHUB_KEY`). Scopes запрашиваются тремя
  уровнями (`SCOPES_WITH_ADDITIONAL` → `SCOPES_OLD` → `SCOPES_OLDEST`) для
  совместимости со старыми Enterprise. Для CI — `process.env.GITHUB_OAUTH_TOKEN`.
- **HTTP — две библиотеки.** REST `@octokit/rest`, GraphQL — **Apollo
  Client**, не `@octokit/graphql`, с `fetchPolicy: 'no-cache'` (свой кэш
  Apollo намеренно выключен), запросы в `.gql`-файлах.
- **Свой ограничитель параллелизма**: `LoggingOctokit`/`RateLogger`
  оборачивают обе библиотеки и держат `bulkhead(140)` из `cockatiel`;
  читаются `x-ratelimit-remaining` (REST) и `rateLimit.remaining` (GraphQL),
  предупреждение при остатке < 1000.
- **ETag / `If-None-Match` / 304 не реализованы нигде.** Проверено по всему
  `src/github`. То самое требование из нашей задачи 2.2, которое в реальном
  эталонном расширении просто не сделано.
- **Ретраев с backoff нет**: только точечные — на GraphQL 401 пересоздать
  креды и повторить один раз, плюс диалог «Try Again/Cancel» на SAML.
- **Фоновых поллеров три, и они разные**:
  - `ReviewManager` — адаптивный backoff 5 → 30 минут с удвоением при
    отсутствии изменений, сброс на 5 мин при изменении, **и полностью
    выключается, пока `!vscode.window.state.focused`**; при возврате фокуса
    старт с джиттером 15–60 с;
  - `NotificationsManager` — `setInterval` 60 с, но **кадэнс переписывается
    заголовком `x-poll-interval` из ответа `GET /notifications`**;
  - поллер webview-панели PR — багованный: не проверяет, что PR уже закрыт,
    и продолжает жечь GraphQL-лимит
    ([#8667](https://github.com/microsoft/vscode-pull-request-github/issues/8667),
    закрыт как «not planned»).
- **Кэш на диске**: `context.globalStorageUri/<userKind>/<authProviderId>/<accountId>`
  — файловый кэш списков пользователей на аккаунт.
- Боли: [#3847](https://github.com/microsoft/vscode-pull-request-github/issues/3847)
  «Rate limit error», [#4813](https://github.com/microsoft/vscode-pull-request-github/issues/4813)
  «making too many requests to GitHub»,
  [#6601](https://github.com/microsoft/vscode-pull-request-github/issues/6601)
  «Exceeding secondary rate limit when refreshing pull request list»,
  [#1629](https://github.com/microsoft/vscode-pull-request-github/issues/1629)
  «Extension host frozen with large document»,
  [#8848](https://github.com/microsoft/vscode-pull-request-github/issues/8848)
  «PR loading takes time and is not optimized for gigantic PR with 1500+ files».

**Три вывода к задаче 2.** Первый: **требование «ETag/If-None-Match» из нашей
задачи 2.2 строже, чем реальность** — эталон его не выполняет, а лимит
экономит совсем другим (ограничитель параллелизма + гейт на фокус окна +
`x-poll-interval` от сервера). Второй: **гейт «обновляем, только пока панель
видима»** (наше требование 2.3) в эталоне реализован и оказался главным
средством от исчерпания лимита — то есть наше требование правильное, и
`view-visible/hidden` в событиях обязателен. Третий: девайс-флоу в эталоне
нет, потому что у хоста есть общий провайдер аутентификации. У нас такого
провайдера нет — значит либо девайс-флоу в плагине (тогда нужны `open-url`,
`wake-after` и секреты), либо `gh auth token` коротким процессом (см. 9.2).

## 11.3 Docker-расширение: они **ушли с сокета на CLI**, осознанно

Это, пожалуй, самое полезное, что нашлось по задаче 5.

- Репозиторий `microsoft/vscode-docker` **архивирован**, разработка переехала
  в [microsoft/vscode-containers](https://github.com/microsoft/vscode-containers).
- Исторически расширение ходило в Docker через **dockerode** — HTTP API по
  unix-сокету/named pipe (настройка `docker.dockerodeOptions` есть с v1.2.0,
  май 2020).
- **Версия 1.23.0, 28 ноября 2022** — цитата из
  [CHANGELOG](https://github.com/microsoft/vscode-docker/blob/main/CHANGELOG.md):
  > «This version includes major changes and rearchitecting to use the Docker
  > CLI exclusively, instead of a mix of the CLI and the HTTP API. This fixes
  > a very common class of issues where the CLI would be working, but the
  > Explorer view would not»

  В том же релизе выкинули поллинг explorer-вью раз в 2 секунды в пользу
  событийного обновления.
- Версия 1.26.1 (сентябрь 2023) — CLI-обёртка вынесена в пакет
  `@microsoft/vscode-container-client`, и он стал мульти-рантаймовым:
  `DockerClient`, `PodmanClient`, `NerdctlClient`, `FinchClient`. Из его
  [README](https://github.com/microsoft/vscode-containers/blob/main/packages/vscode-container-client/README.md):
  «Each of the runtime clients provide a command line to execute and a
  function to parse the output».
  `dockerode` в текущем коде **не встречается ни разу**.
- **Логи** — не output channel и не webview, а **VS Code Task API**:
  `viewContainerLogs.ts` собирает `docker logs -f <container>` и запускает
  через `TaskCommandRunnerFactory({ taskName: 'Logs: <container>',
  alwaysRunNew: true, focus: true })`, то есть `vscode.Task` +
  `ShellExecution`, вывод — во вкладке терминала.
- **Метрики** — так же: `stats.ts` запускает `docker stats --all` задачей.
  **Графиков CPU/памяти нет вообще** — сырой текст в терминале.
- Цена перехода зафиксирована честно:
  [#3779](https://github.com/microsoft/vscode-docker/issues/3779) «Slow
  impacts on Containers view since version 1.23.0» — обновление вью выросло
  с ~0,5 с на HTTP API до >5 с на CLI (позже частично починили).
  Плюс [#4259](https://github.com/microsoft/vscode-docker/issues/4259) —
  `docker context ls --format=...` дёргается постоянно и грузит CPU, даже
  когда Docker не запущен (закрыт как «not planned»).
  И баг ровно в новом слое:
  [vscode-containers#540](https://github.com/microsoft/vscode-containers/issues/540)
  «spawnStreamAsync should end provided pipes on all failure paths to avoid
  caller hangs» — зависание вызывающего из-за незакрытых труб.
  И старая боль сокета:
  [#4035](https://github.com/microsoft/vscode-docker/issues/4035)
  «[Ubuntu] Permission denied while trying to connect to the Docker daemon».

**Вывод к задаче 5, теперь с прецедентом.** Самое популярное Docker-расширение
в мире, имея полный доступ к unix-сокету из Node, **сознательно от него
отказалось в пользу CLI**, потому что расхождение «CLI работает, а мы нет»
было главным классом багов. Наша задача 5.1 предлагает выбрать — выбор
сделан за нас чужим опытом: **CLI**. Нам это удобно вдвойне: unix-сокета в
WASI всё равно нет, а долгий процесс с потоковым выводом нужен и для задачи 4.

Заодно снимается и требование 5.4 «разбирать 8-байтный мультиплексированный
заголовок Docker»: `docker logs` в CLI уже демультиплексирует.

---

# Часть 12. Neovim — хост без запретов, и что из этого выходит

Neovim — противоположный полюс: плагин это Lua **в том же процессе**, без
песочницы, без надзора, с прямым доступом к libuv. Полезно ровно тем, что
показывает, чем платят за полную свободу.

## 12.1 mason.nvim — «скачать бинарник» без хостового HTTP

- **HTTP-клиента нет, есть шелл-аут.** `lua/mason-core/fetch.lua` — цепочка
  `curl():or_else(wget):or_else(platform_specific)`: на Unix
  `curl -fsSL -X {method} --connect-timeout 30 {url}`, на Windows
  PowerShell `Invoke-WebRequest -UseBasicParsing`
  ([fetch.lua](https://raw.githubusercontent.com/mason-org/mason.nvim/main/lua/mason-core/fetch.lua)).
  README требует наличия `git`, `curl`/`wget`, `unzip`, `tar`/`gtar`, `gzip`
  ([README](https://github.com/mason-org/mason.nvim/blob/main/README.md#requirements)).
- **Распаковка — тоже шелл-аут**: `tar --no-same-owner -xvf`, `unzip -d .`,
  `gzip -d`, на Windows цепочка `Expand-Archive` → 7z → peazip → WinRAR
  ([std.lua](https://raw.githubusercontent.com/mason-org/mason.nvim/main/lua/mason-core/installer/managers/std.lua)).
- **`chmod` — нативно**: `uv.fs_chmod(path, mode)` с битовой арифметикой прав
  ([fs.lua](https://raw.githubusercontent.com/mason-org/mason.nvim/main/lua/mason-core/fs.lua)).
- **Хеш скачанного артефакта не проверяется вовсе.** Единственный sha256 в
  кодовой базе — хэш **списка source-URL** для инвалидации кэша реестра
  (`lua/mason-registry/sources/init.lua`). Целостность держится на HTTPS.
- **Свой async-рантайм**: `mason-core/async` — `coroutine.create/resume/yield`
  поверх `vim.loop`, со своими `Promise`, `await`, `promisify`, `scheduler()`,
  `run_blocking`, и своими `Condvar`/`Semaphore`/`Channel`
  ([async/init.lua](https://raw.githubusercontent.com/mason-org/mason.nvim/main/lua/mason-core/async/init.lua)).
- **Свой UI-реконсилер**: `Ui.Node`/`Ui.Keybind`/`Ui.When` во floating-окне
  ([display.lua](https://raw.githubusercontent.com/mason-org/mason.nvim/main/lua/mason-core/ui/display.lua)).
- Больное: PATH расходится с шеллом
  ([#776](https://github.com/mason-org/mason.nvim/issues/776),
  [#1765](https://github.com/mason-org/mason.nvim/issues/1765)); нет пиннинга
  версий ([#1701](https://github.com/mason-org/mason.nvim/issues/1701),
  [#1956](https://github.com/mason-org/mason.nvim/issues/1956)); ломается
  реестр ([#1549](https://github.com/mason-org/mason.nvim/issues/1549),
  [#1691](https://github.com/mason-org/mason.nvim/issues/1691)).

**Что он построил сам, потому что хост не дал:** HTTP-клиент (через процессы),
распаковку (через процессы), async-рантайм, UI-фреймворк, кэш реестра.
Пять велосипедов ради одной задачи. Наши `download(url, dest, unpack, sha256)`
и `wake-after` убирают три из пяти.

**Что он НЕ строил, потому что хост дал:** JSON-RPC. `nvim-lspconfig`
вызывает `vim.lsp.start(config)`, а `Content-Length`-обрамление живёт в
ядре — `runtime/lua/vim/lsp/rpc.lua`
([источник](https://raw.githubusercontent.com/neovim/neovim/master/runtime/lua/vim/lsp/rpc.lua)).
Третий независимый случай (после Zed и Lapce), когда **LSP-протокол — в ядре,
а плагин только указывает команду.**

## 12.2 octo.nvim — панель PR без HTTP

- Транспорт — **только `gh` CLI** через `plenary.job` (обёртка над
  `jobstart()`): `gh api graphql ...` / `gh api {endpoint}`
  ([gh/init.lua](https://raw.githubusercontent.com/pwntester/octo.nvim/master/lua/octo/gh/init.lua)).
- При этом собственный GraphQL-слой огромен: `fragments.lua` ~51 КБ,
  `queries.lua` ~40 КБ, `mutations.lua` ~31 КБ.
- Авторизация — целиком `gh`. Имя пользователя добывается **парсингом
  текста** `gh auth status --hostname {host}`. И ломается, когда `gh` меняет
  формат вывода ([#466](https://github.com/pwntester/octo.nvim/issues/466)).
- Свой обход несовместимости версий CLI: `native_slurp()` вручную склеивает
  JSON-страницы, потому что старые сборки `gh` не знают `--paginate --slurp`.
- Рендер — буферы с extmarks (`OCTO_COMMENT_NS`/`OCTO_THREAD_NS`), а не
  virtual text.
- Больное: [#568](https://github.com/pwntester/octo.nvim/issues/568),
  [#276](https://github.com/pwntester/octo.nvim/issues/276) (Enterprise),
  [#513](https://github.com/pwntester/octo.nvim/issues/513) (дрейф GraphQL-схемы
  GitHub), [#1231](https://github.com/pwntester/octo.nvim/issues/1231)
  (`unknown flag: --commit`), [#815](https://github.com/pwntester/octo.nvim/issues/815)
  (нет live-обновлений вообще).

**Цена «через CLI» названа точно**: три из пяти багов — это несовместимость
версий чужого CLI и парсинг его текстового вывода. Для задачи 2 это значит:
`gh auth token` (одна строка на stdout, формат стабильный) — нормально;
`gh api graphql` вместо своего HTTP — сомнительно; `gh auth status` парсить —
нет.

## 12.3 overseer.nvim — раннер, который не написал ANSI-парсер

- Две стратегии запуска. `strategy/jobstart.lua` (умолчание): `jobstart()`,
  при `use_terminal = true` (умолчание) — `vim.api.nvim_open_term(bufnr,
  {on_input=...})` и `nvim_chan_send(term_id, ...)`. **ANSI/VT100 полностью
  разбирает встроенный терминальный эмулятор Neovim (libvterm); своего
  парсера у плагина нет.** Альтернатива `strategy/system.lua` — `vim.system()`
  в обычный буфер, ANSI не интерпретируется, только `\r` вырезается.
- Зависимости — компонент `component/dependencies.lua`: на `on_pre_start`
  запускает зависимости (параллельно или `sequential = true`) и держит старт
  родителя до `STATUS.SUCCESS`. Не планировщик графа, а гейтинг per-task.
- Watch — `component/restart_on_save.lua`, два режима: `autocmd`
  (`BufWritePost`) и `uv` — настоящий рекурсивный
  `vim.uv.new_fs_event():start(path, {recursive=true}, vim.schedule_wrap(cb))`
  с дебаунсом.
- Разбор ошибок — `errorformat`/quickfix ядра, **своя** реализация
  VS Code-style `problem_matcher` и своя `parselib`.
- Уборка процессов — хук `VimLeavePre` с `jobstop()` и SIGTERM → SIGKILL
  через 5 с, потому что SIGHUP от Neovim слушают не все
  ([overseer#46](https://github.com/stevearc/overseer.nvim/issues/46),
  [neovim#23360](https://github.com/neovim/neovim/issues/23360)).

**Два вывода к задаче 4.** Первый, и он важный: **требование «свой парсер SGR»
из задачи 4.2 — лишнее**, если хост отдаёт уже разобранные строки. Overseer
не написал парсер именно потому, что хост даёт терминал как сервис. У нас
хост тоже терминальный — грех этим не воспользоваться. Второй: настоящего
DAG не сделал и overseer — компонентный гейтинг зависимостей и всё.

## 12.4 lazydocker — единственный, кто реально говорит с сокетом

И полезно посмотреть, чем он за это платит.

- **Официальный Go SDK Engine API по unix-сокету**:
  `client.NewClientWithOpts(client.WithTLSClientConfigFromEnv(),
  client.WithAPIVersionNegotiation(), client.WithHost(dockerHost))`
  ([docker.go](https://raw.githubusercontent.com/jesseduffield/lazydocker/master/pkg/commands/docker.go));
  `client.FromEnv()` сознательно не используется — конфликтует с
  `WithAPIVersionNegotiation`.
- **Логи** — `ContainerLogs(ctx, id, LogsOptions{Follow: true, ...})`, для
  TTY-контейнеров `io.Copy`, для не-TTY — демультиплексация через
  `stdcopy.StdCopy`, рендер по тикеру 200 мс
  ([container_logs.go](https://raw.githubusercontent.com/jesseduffield/lazydocker/master/pkg/gui/container_logs.go)).
- **Статистика** — `ContainerStats(ctx, id, true)`, построчный NDJSON через
  `bufio.NewScanner`, CPU%/mem% пересчитываются из кумулятивных счётчиков
  вручную.
- **Но `attach` всё равно шеллится**:
  `c.OSCommand.NewCmd("docker", "attach", "--sig-proxy=false", c.ID)` с
  комментарием `// TODO: use SDK` — интерактивный PTY через API-клиент
  требует raw HTTP hijacking, и это не сделали. Compose — тоже шелл-аут.

То есть **даже там, где сокет доступен и есть официальный SDK, половина
работы всё равно уходит в CLI.** И это на Go, в нативном процессе. В wasm с
отсутствующим AF_UNIX разговор о сокете просто не начинается.

Neovim-обёртки над Docker, для полноты: `telescope-docker.nvim` — `plenary.job`
и `docker ... --format json`; `lazydocker.nvim` вообще открывает бинарник
`lazydocker` в `:terminal`.

## 12.5 Что Neovim как хост делает хорошо, и что плохо

**Хорошо** (и нам будет трудно повторить):

- **Терминал как сервис хоста.** `nvim_open_term` + libvterm — и ни один
  плагин не пишет ANSI-парсер. У нас хост терминальный; это надо отдать.
- **Протокол в ядре там, где он общий.** `vim.lsp.rpc` избавил всю экосистему
  от `Content-Length`. Противоположный пример — octo, паразитирующий на тексте
  чужого CLI, и три бага из-за этого.
- **Дешёвый вызов.** `vim.uv` — прямой биндинг в общем адресном пространстве;
  построчное чтение stdout стоит копейки. У нас каждый вызов — копирование
  через границу песочницы. Значит наши примитивы должны быть **крупнее**:
  не «дай байт», а «дай последние N строк».

**Плохо** (и мы это исправляем самим выбором wasm):

- **Изоляции нет никакой.** `:sandbox` — узкий opt-in для eval-выражений,
  `vim.secure.trust` — про доверие локальному `.nvimrc`, не про права
  плагина. Загруженный плагин имеет `io.*`, `os.execute`, `vim.loop.spawn`.
- **Надзора нет.** `vim.wait()` — добровольная уступка, не защита. Реальные
  заморозки: [neovim#9402](https://github.com/neovim/neovim/issues/9402),
  [#12095](https://github.com/neovim/neovim/issues/12095),
  [#11944](https://github.com/neovim/neovim/issues/11944),
  [rust-analyzer#7066](https://github.com/rust-lang/rust-analyzer/issues/7066),
  [gitsigns#1015](https://github.com/lewis6991/gitsigns.nvim/issues/1015),
  [LazyVim#1581](https://github.com/LazyVim/LazyVim/issues/1581) — во всех
  случаях лечение только `kill -9` или Ctrl-C.
- **Ловушка «быстрого контекста» (E5560)** — из колбэка libuv нельзя звать
  большинство API, только `vim.schedule()`. Все три разобранных плагина
  оборачивают **каждый** колбэк в `vim.schedule_wrap`. Ошибка обнаруживается
  в рантайме, а не типами.
- **Async в ядре появился только в 2025.** `vim.async` (`run/await/pawait/wrap`,
  `Task`, `Semaphore`, отмена) смёржен
  [PR #34473](https://github.com/neovim/neovim/pull/34473), документация
  дорабатывалась ещё [в сентябре 2026](https://github.com/neovim/neovim/pull/41798).
  До этого mason-core/async, plenary.async и nvim-nio годами писали одно и то
  же поверх одних и тех же колбэков libuv.

**Последний пункт — прямой урок нам.** Если SDK не даст автору внятной формы
записи «сделай и дождись», каждый серьёзный плагин напишет свою, и они будут
несовместимы. Это аргумент не за `await` в WIT, а за `await` **в SDK**.

---

# Часть 13. Необычные решения, которые проще привычных

## 13.1 Raycast — наша модель UI, но с патчами вместо снимков

Raycast — это ровно наша конструкция: плагин на JS описывает интерфейс
данными, рисует нативный хост. Механика описана их же блогом
([how-raycast-api-extensions-work](https://www.raycast.com/blog/how-raycast-api-extensions-work)):

> расширение пишет React поверх закрытого набора компонентов; кастомный
> **react-reconciler** превращает изменения в JSON-дерево; новое дерево
> сравнивается с предыдущим через **JSON Patch**; **патчи** уходят по
> **JSON-RPC** через процессную границу в Swift-хост, который строит из них
> нативный AppKit.

Никакого webview — и это названо прямо: отказ от «second-class mini-app,
что показывается во фрейме».

Словарь закрытый, HTML-escape-hatch нет: `List` (+`List.Item`, `List.Section`,
`List.Dropdown`, `List.EmptyView`, `List.Item.Detail`), `Grid`, `Detail`,
`Form`, `ActionPanel`/`Action.*`, `MenuBarExtra`
([api-reference](https://developers.raycast.com/api-reference/user-interface/list)).

**Что отсюда брать.** У нас снимок — целиком, до 128 КиБ и 2000 узлов (PL11).
Raycast шлёт **разницу**. Для задачи 4 (2000 строк живого вывода с
автопрокруткой) и задачи 5 (логи 5000 строк) разница между «весь снимок
каждый кадр» и «патч» — это разница между работает и не работает. Стоит
посчитать, во что нам обойдётся `patch` рядом с `snapshot`.

**Сервисы хоста**, каждый — прямой ответ на одно из наших требований:

| Сервис | Что даёт | Наша задача |
|---|---|---|
| `LocalStorage` | string/number/boolean, общие между командами расширения, изолированы между расширениями; «not meant to store large amounts of data» ([док](https://developers.raycast.com/api-reference/storage)) | состояние плагина |
| `Cache` | дисковый LRU с `capacity` (умолчание 10 МБ) и `namespace`, в памяти только индекс, есть `subscribe()` ([док](https://developers.raycast.com/api-reference/cache)) | 2.5, 4.6 (история с потолком) |
| `OAuth.PKCEClient` | **хост сам открывает системный браузер и сам ловит редирект**; схемы `https://raycast.com/redirect?packageName=...`, `raycast://oauth?package_name=...` ([док](https://developers.raycast.com/api-reference/oauth)) | 2.1 |
| `getPreferenceValues` | preferences декларируются в `package.json` (`textfield`/`password`/`checkbox`/`dropdown`/`appPicker`/`file`/`directory`), типы генерируются в `raycast-env.d.ts` | наши `plugins.<id>.*`; **`password` как тип настройки** — вот и место для токена |
| `showToast`/`showHUD` | тост, а если окно Raycast закрыто — падает в HUD | `window.notify` |

**Процессы.** Санкционированный путь — `runAppleScript` (таймаут 10 с,
`signal` для отмены) и `useExec`. Проверено по исходникам: `useExec`
использует `node:child_process.spawn`, **и стрима нет** — `exec-utils.ts`
буферизует stdout/stderr в массив чанков (`bufferStream`, потолок 80 МБ) и
отдаёт только по завершении
([exec-utils.ts](https://raw.githubusercontent.com/raycast/utils/main/src/exec-utils.ts)).

**`usePromise`/`useCachedPromise` — вот это стоит украсть.** Один хук даёт:
`execute: false` (ленивый запуск), `abortable` (AbortController, автоматически
прерывает предыдущий при смене аргументов), `revalidate()`, `mutate()` с
оптимистичным обновлением, и **stale-while-revalidate** — кэш-ключ из массива
аргументов, `keepPreviousData` против мигания
([док](https://developers.raycast.com/utilities/react-hooks/usecachedpromise)).
То есть всё, что в задаче 2 расписано на полстраницы (отмена висящих
запросов, показ старых данных с пометкой offline, ревалидация после
появления панели) — это **один хук в SDK**, а не набор импортов хоста.

**Жизненный цикл — и вот тут Raycast нам не годится.** Свежий Node-процесс на
каждый запуск команды; при возврате в корень команда не размонтируется, а
убивается. Мейнтейнер объясняет это прямо в
[issue #2022](https://github.com/raycast/extensions/issues/2022):

> «when you pop back to root, the command gets completely terminated and
> removed from the runtime. This is to prevent situations where the command
> would continue performing long-running async. operations that might further
> delay unloading»

Фоновый режим — только поле `interval` в манифесте (минимум 10 секунд, для
`mode: "no-view"`/`"menu-bar"`), «actual scheduling is not exact», для
установленных из Store выключен до первого ручного запуска, при превышении
лимита памяти команда убивается
([док](https://developers.raycast.com/information/lifecycle/background-refresh)).

Боли: [#30385](https://github.com/raycast/extensions/issues/30385)
«`frontend:main.extensionHost.render timed out after 5000ms`»,
[#28217](https://github.com/raycast/extensions/issues/28217) «a stuck lsof
child process should be timed out and terminated»,
[#15576](https://github.com/raycast/extensions/issues/15576) — просьба о
поддержке долгоживущих скриптов.

**Итого по Raycast:** UI-модель и SDK-хуки — брать; модель жизни — нет, она
ровно та, которой владелец не хочет, и Raycast за неё уже критикуют.

## 13.2 Obsidian — `requestUrl` и «регистрируй всё»

- **`requestUrl()`** — «HTTP/HTTPS requests without any CORS restrictions»
  ([док](https://docs.obsidian.md/Reference/TypeScript+API/requestUrl)).
  Плагин живёт в рендерере с полным DOM, но сеть ему дают **через хост** —
  потому что браузерный `fetch` упирается в CORS. Точный аналог нашего
  довода «запрос исполняет зрелая библиотека на хосте».
  Ограничение известно и признано: **тело ответа стримить нельзя**
  ([forum](https://forum.obsidian.md/t/support-streaming-the-request-and-requesturl-response-body/87381)) —
  и это больно ровно там же, где у нас: LLM-стриминг, Ollama.
- **`Vault` против `adapter`**: высокоуровневый API для файлов внутри
  хранилища с рекомендацией предпочитать `process()` — атомарный
  read-modify-write колбэк; `adapter` — низкоуровневый, единственный способ
  до скрытых директорий ([док](https://docs.obsidian.md/Plugins/Vault)).
- **«Регистрируй всё, чтобы оно снялось само»** — главный паттерн.
  `this.registerEvent(...)`, `this.registerInterval(...)`,
  `this.registerDomEvent(...)`, универсальный `Component.register(callback)`.
  Документация объясняет прямо: «Any registered event handlers need to be
  detached whenever the plugin unloads. The safest way to make sure this
  happens is to use the `registerEvent()` method»
  ([док](https://docs.obsidian.md/Plugins/Events)). Забыл обернуть
  `setInterval` — таймер переживает выключение плагина
  ([forum](https://forum.obsidian.md/t/memory-leak-after-turning-off-plugin/48567)).
- Мобильные: `isDesktopOnly` — обязательное поле манифеста, потому что
  «The Node.js API, and the Electron API aren't available on mobile devices»
  ([док](https://docs.obsidian.md/Plugins/Getting+started/Mobile+development)).
- Песочницы нет, и это признано официально: «Due to technical limitations,
  Obsidian cannot reliably restrict plugins to specific permissions or access
  levels» ([obsidian.md/help/plugin-security](https://obsidian.md/help/plugin-security)),
  с реальным инцидентом доставки RAT через плагин
  ([HN](https://news.ycombinator.com/item?id=48088576)).

**Что брать.** Паттерн «register everything» у Obsidian — дисциплина автора,
и поэтому течёт. У нас **это можно сделать структурно**: у нас уже есть
владельцы эффектов (PL, «процесс принадлежит владельцу и умирает с ним») и
ресурсы component model с `drop`. То есть мы получаем даром то, за что
Obsidian платит багами. Стоит это назвать вслух как преимущество.

## 13.3 Tauri — канал вместо шины, и разрешения файлом

Две идеи, обе прикладные.

**1. Для потока — выделенный упорядоченный канал, а не общая шина событий.**
Документация Tauri прямо предупреждает: события — обычный JSON, «not suitable
for bigger messages», порядок при частой асинхронной эмиссии не гарантирован;
`tauri::ipc::Channel<T>` «designed to be fast and deliver ordered data» и
используется внутри самого Tauri для **прогресса скачивания, вывода дочерних
процессов и WebSocket-сообщений**
([док](https://v2.tauri.app/develop/calling-frontend/)). Это буквально наши
задачи 1.1, 4.2, 5.4.

**2. Форма API долгого процесса без потоков.** `tauri-plugin-shell`:

```rust
Command::spawn() -> Result<(Receiver<CommandEvent>, CommandChild), Error>

enum CommandEvent {
    Stdout(Vec<u8>),   // построчно, если не raw-режим
    Stderr(Vec<u8>),
    Error(String),
    Terminated(TerminatedPayload),
}
```
([docs.rs](https://docs.rs/tauri-plugin-shell/latest/tauri_plugin_shell/process/enum.CommandEvent.html))

Это **самая близкая к нам форма**: долгий процесс — не поток байт, а
**приёмник событий** плюс хендл с `write()`/`kill()`. Ровно то, что ложится
на нашу событийную модель без всякого `wasi:io`.

Права — гранулярны по операции: `allow-execute`, `allow-spawn`, `allow-kill`,
`allow-stdin-write`, всё закрыто по умолчанию
([док](https://tauri.app/reference/javascript/shell/)). Формат разрешения:

```toml
[[permission]]
identifier = "my-identifier"
commands.allow = ["read_file"]
[[permission.scope.allow]]
my-scope = "$HOME/*"
[[permission.scope.deny]]
my-scope = "$HOME/secret"
```
— `deny` побеждает `allow`
([док](https://v2.tauri.app/security/permissions/)), а capability-файлы
привязывают набор прав к конкретным окнам ([док](https://v2.tauri.app/security/capabilities/)).

Больное: [#7706](https://github.com/tauri-apps/tauri/issues/7706) «Deprecate
JSON in IPC» (накладные расходы сериализации),
[#9190](https://github.com/tauri-apps/tauri/issues/9190) (неэффективная
конвертация `Vec<u8>` → `serde_json::Value` при чтении файлов),
[#10185](https://github.com/tauri-apps/tauri/issues/10185) (миграция v1→v2
генерирует слишком широкие ACL).

## 13.4 Emacs — filter/sentinel, модель без futures вообще

Контракт короткий и его стоит выписать целиком:

- **filter** — `(process, output-string)`, вызывается порциями произвольного
  размера, **без гарантии границ**: «может прийти 200 символов один раз или
  пять раз по 40»
  ([elisp manual](https://www.gnu.org/software/emacs/manual/html_node/elisp/Filter-Functions.html));
- **sentinel** — `(process, event-string)` при смене статуса (`"finished\n"`,
  `"exited abnormally with code N\n"`, `"connection broken by remote peer\n"`),
  работает **только пока Emacs ждёт**, и на время своего выполнения
  обнуляется, чтобы не вызваться рекурсивно
  ([elisp manual](https://www.gnu.org/software/emacs/manual/html_node/elisp/Sentinels.html)).

Цена задокументирована самим руководством: `accept-process-output` **не
обещает** быстро вернуться — «its purpose is to let Emacs read output, not to
wait as little as possible»
([elisp manual](https://www.gnu.org/software/emacs/manual/html_node/elisp/Accepting-Output.html)),
а тяжёлый filter буквально держит редактор.

**`jsonrpc.el` — как сделать LSP на одних колбэках.**
`jsonrpc--process-filter` — стейтфул-парсер: хранит ожидаемое число байт в
слоте соединения, разбирает `Content-Length: N\r\n\r\n<json>`, буферизует
неполные сообщения **между вызовами filter**. И — важное — готовые сообщения
**не обрабатываются внутри filter**, а кладутся в очередь и разбираются
таймером верхнего уровня, чтобы не ловить реентерабельность
([jsonrpc.el](https://raw.githubusercontent.com/emacs-mirror/emacs/master/lisp/jsonrpc.el)).

**Прямо к нашему открытому вопросу.** Emacs — однопоточный, нереентерабельный
хост, ровно как наша инстанция wasmtime. И он решил задачу «LSP по stdio»
двумя колбэками плюс очередью. Нам не нужен ни реактор в госте, ни право
ждать: нужен `process-output(operation, bytes)` в гостя и дисциплина «не
делай работу в обработчике».

Оговорка честная: Emacs-плагин **может** заблокировать всё, и жалобы «Emacs
is blocked» — это они. У нас на это есть эпохи и дедлайн на вход, чего у
Emacs нет.

## 13.5 tmux и Nushell — два текстовых протокола

**tmux.** Control mode (`tmux -C`) — «a simple text-only protocol»: команды
построчно, ответы в обёртке `%begin <ts> <n> <flags>` … `%end`/`%error`,
асинхронные нотификации с префиксом `%` — `%output` (вывод панели,
непечатаемые байты в восьмеричном экранировании), `%session-changed`,
`%window-add`, `%subscription-changed` (не чаще раза в секунду)
([wiki](https://github.com/tmux/tmux/wiki/Control-Mode)). «Плагины» — шелл-скрипты
на хуках (`set-hook` + `run-shell`), `#{}` для запроса состояния текстом,
`display-popup` для всплывающей панели. Никакого API и песочницы, и на этом
стоит вся экосистема управления сессиями.

Полезное: **`%subscription-changed` не чаще раза в секунду** — то есть даже
tmux, отдавая поток вывода панели, ограничивает темп нотификаций. Наш
«хвост экрана» должен делать так же.

**Nushell.** Протокол уже разбирал в части 6; добавлю две вещи из
документации:

- Стриминг: `PipelineDataHeader` = Empty / Value / `ListStream` / `ByteStream`,
  дальше `Data`-сообщения, `Ack` — обратное давление, `Drop`/`End` — конец
  ([protocol reference](https://www.nushell.sh/contributor-book/plugin_protocol_reference.html)).
- **Плагины долгоживущие, и у них есть сборщик мусора**: «automatically stops
  plugins that are not actively in use after a period of time (by default,
  10 seconds)», настраивается `$env.config.plugin_gc` глобально или по
  плагину, отключается опцией `GcDisabled` из протокола
  ([book/plugins](https://www.nushell.sh/book/plugins.html)).

**Последнее — готовый ответ на требование 1.2** («закрыли последнюю панель на
worktree — сервер гасится через таймаут 60 с, не сразу»). Это не выдумка
нашей задачи, это стандартный паттерн: **idle-GC с настраиваемым порогом**.
И правильное место для него — хост, а не плагин.

---

# Часть 14. (а) Сводная таблица: задача × реальный плагин × API хоста

Сокращения в колонке «API хоста»: **proc** — короткий процесс; **proc∞** —
долгий процесс с потоковым вводом-выводом; **http** — запрос целиком;
**http↓** — потоковое тело; **dl** — скачать файл на диск; **fs** — файлы;
**watch** — вотчер каталога; **timer** — будильник; **sec** — секреты;
**state** — состояние на диске; **ui** — интерфейс хоста; **term** —
терминал/сессия как сервис; **url** — открыть браузер; **notify** —
уведомление; **cfg** — настройки; **auth** — провайдер аутентификации хоста.

## Задача 1. LSP с автоустановкой сервера

| Реальный плагин | Что использует у хоста | Что построил сам | Больное |
|---|---|---|---|
| **rust-analyzer для VS Code** | proc (`rustup which`, `patchelf`), fs (`workspace.fs.stat`), state (`Memento`), cfg, ui (статус-бар), **proc∞ через `vscode-languageclient` (stdio)** | свой порядок разрешения сервера; свой health-протокол `rust-analyzer/serverStatus` поверх LSP | [#21302](https://github.com/rust-lang/rust-analyzer/issues/21302) память 2,5 ГБ; [#13164](https://github.com/rust-lang/rust-analyzer/issues/13164) сервер висит фоном при 100% CPU; [#11149](https://github.com/rust-lang/rust-analyzer/issues/11149) прокси 407. **Скачивание убрали в 2021** — бинарник в per-platform VSIX |
| **Zed language extensions** | **dl** (`download-file` c распаковкой), `make-file-executable`, `latest-github-release`, `current-platform`, `worktree.which`, `get-settings`, статус установки | четырёхступенчатую проверку «уже есть», версионные каталоги, удаление старых версий | кэш в памяти теряется при перезагрузке расширения; `fetch` не ограничен правами вовсе |
| **Lapce** | **`StartLspServer` + `SendLspRequest`/`SendLspNotification`** — сервер держит хост, плагин только говорит с ним; `ExecuteProcess` | — | — (единственная модель, где wasm-плагин управляет LSP, не держа stdio) |
| **mason.nvim + nvim-lspconfig** | proc (`uv.spawn`), fs (`uv.fs_chmod`), **proc∞ через `vim.lsp.start` — framing в ядре** | HTTP через curl/wget/PowerShell; распаковку через tar/unzip; свой async-рантайм; свой UI | хеш артефакта **не проверяется вовсе**; [#776](https://github.com/mason-org/mason.nvim/issues/776)/[#1765](https://github.com/mason-org/mason.nvim/issues/1765) PATH; [#1701](https://github.com/mason-org/mason.nvim/issues/1701) нет пиннинга версий |
| **Helix** | — (плагинов нет) | — | LSP объявляется в `languages.toml`; [PR #8675](https://github.com/helix-editor/helix/pull/8675) со Steel не влит третий год |

**Что из этого следует для нас.** Ни в одном из пяти случаев **плагин не
владеет stdio-потоком к LSP**: либо библиотека (VS Code), либо ядро (Zed,
Neovim, Lapce), либо конфиг (Helix). Требование 1.2 нашей задачи —
единственное во всём списке, у которого нет ни одного прецедента. Значит
либо мы даём `proc∞` в общем виде (и тогда плагин пишет `Content-Length`
сам, как никто не делает), либо мы даём LSP как сервис хоста (как Lapce), и
тогда плагин занимается только установкой и панелью.

## Задача 2. Панель pull request'ов

| Реальный плагин | Что использует у хоста | Что построил сам | Больное |
|---|---|---|---|
| **GitHub PR для VS Code** | **auth** (`authentication.getSession`, токен не хранит вообще), state (`globalState` + файловый кэш в `globalStorageUri`), timer×3, ui (TreeView + webview + Comments API), cfg, url | ограничитель параллелизма `cockatiel bulkhead(140)`; свой rate-limit-логгер; адаптивный поллер 5→30 мин **с гейтом на фокус окна**; трёхуровневые наборы scopes | [#3847](https://github.com/microsoft/vscode-pull-request-github/issues/3847), [#4813](https://github.com/microsoft/vscode-pull-request-github/issues/4813), [#6601](https://github.com/microsoft/vscode-pull-request-github/issues/6601) — лимиты; [#1629](https://github.com/microsoft/vscode-pull-request-github/issues/1629) «Extension host frozen»; [#8667](https://github.com/microsoft/vscode-pull-request-github/issues/8667) поллер закрытого PR жжёт лимит. **ETag не реализован нигде** |
| **gh-dash** | — (отдельный бинарник, `gh`-расширение) | всё: GraphQL-запросы, поллер `tea.Tick`, UI | [#342](https://github.com/dlvhdr/gh-dash/issues/342)/[#367](https://github.com/dlvhdr/gh-dash/issues/367) GraphQL node limit; [#551](https://github.com/dlvhdr/gh-dash/issues/551) токен не находится. **Авторизации нет — берёт токен `gh`** |
| **octo.nvim** | proc (`plenary.job` → `gh api`) | ~120 КБ GraphQL-фрагментов; обход `--paginate --slurp`; парсинг текста `gh auth status` | [#466](https://github.com/pwntester/octo.nvim/issues/466) формат `gh auth status` сменился; [#513](https://github.com/pwntester/octo.nvim/issues/513) дрейф схемы; [#1231](https://github.com/pwntester/octo.nvim/issues/1231) флаг `gh`; [#815](https://github.com/pwntester/octo.nvim/issues/815) нет live-обновлений |
| **Raycast (общая модель)** | **`OAuth.PKCEClient`** — хост открывает браузер и ловит редирект; `LocalStorage`, `Cache`, `useCachedPromise` (SWR + abort) | — | команда убивается при возврате в корень ([#2022](https://github.com/raycast/extensions/issues/2022)); фон только `interval` ≥ 10 с |

**Следствие.** Требования 2.2 нашей задачи (ETag, 3 ретрая с джиттером)
строже эталона. Эталон экономит лимит **другим**: гейт на видимость,
ограничитель параллелизма, `x-poll-interval` от сервера. А девайс-флоу
нужен только если нет `gh` — и это стоит проверять первым делом.

## Задача 3. Оркестратор агентов

| Реальный инструмент | Что использует | Что построил сам | Больное |
|---|---|---|---|
| **Orca** | PTY в отдельном detached-демоне; хуки агентов по loopback HTTP; OSC 9999 в потоке PTY; `git worktree add/remove` | трёхуровневую детекцию состояния; `restoredUnconfirmed` для устаревших статусов; `AGENT_STATUS_STALE_AFTER_MS = 30 мин` | **плагин Orca не может ни читать хвост терминала, ни создать worktree, ни запустить процесс** — capability-набор v0 этого не содержит |
| **herdr** | тот же набор, плюс JSON-RPC API демона с ~90 методами: `PaneRead`, `PaneWaitForOutput`, `AgentStart/Prompt/Wait`, `EventsSubscribe`; передача fd PTY через `SCM_RIGHTS` | декларативный regex-движок детекции в TOML на агента | плагин — внешний процесс с полным доступом к API, **песочницы нет вовсе** |
| **Claude Code agent teams** | tmux/iTerm2 для панелей; хуки `TeammateIdle`/`TaskCreated`/`TaskCompleted`; `--output-format stream-json`; `--resume <session-id>` | общий task-list с файловой блокировкой; почтовые ящики в `~/.claude/teams/*/inboxes/` | плагин-API для этого нет |
| **claude-squad, Vibe Kanban, Conductor, Crystal** | tmux + git worktree (claude-squad); веб-сервер + worktree (Vibe Kanban); REST+MCP+webhook (Conductor) | всё | **плагин-API нет ни у кого, кроме Conductor** (и тот снаружи) |

## Задача 4. Раннер задач

| Реальный плагин | Что использует | Что построил сам | Больное |
|---|---|---|---|
| **VS Code Tasks** | терминал (всегда, даже для `CustomExecution` через `customPtyImplementation`), `Pseudoterminal`, watch через `isBackground` + `problemMatcher.beginsPattern/endsPattern` | — | `dependsOrder` только `parallel`/`sequence`, «not recursive», без DAG |
| **Task Explorer** | `TaskProvider` API, globs, webview («Task Monitor») | свои провайдеры вместо встроенных (встроенный npm давал «random significant lag», свой «~20-25x faster»); требует выключить `npm.autoDetect` и др., иначе дубли | частично проприетарен с v3 |
| **overseer.nvim** | `jobstart(pty)` → **`nvim_open_term` + libvterm разбирает ANSI**; `vim.uv.new_fs_event` (recursive) для watch; `errorformat` | унификацию двух стратегий; свой VS Code-style `problem_matcher`; свою `parselib`; уборку SIGTERM→SIGKILL на `VimLeavePre` | [overseer#46](https://github.com/stevearc/overseer.nvim/issues/46) / [neovim#23360](https://github.com/neovim/neovim/issues/23360) — SIGHUP при выходе слушают не все |
| **Zed tasks** | терминал (PTY) | — | `dependsOn` **отвергнут явно** (`vscode_format.rs:94-100`) |
| **just / mise** | — | — | дают `just --dump --dump-format json`, `mise tasks ls --json`, `mise tasks deps --dot` — парсер не нужен |

## Задача 5. Docker

| Реальный плагин | Что использует | Что построил сам | Больное |
|---|---|---|---|
| **VS Code Container Tools** | **`docker` CLI через Task API** (`vscode.Task` + `ShellExecution`), TreeView, cfg | мульти-рантаймовую CLI-абстракцию `@microsoft/vscode-container-client` (Docker/Podman/nerdctl/Finch), парсеры вывода | **ушли с unix-сокета на CLI в 1.23.0 (ноябрь 2022)** — «fixes a very common class of issues where the CLI would be working, but the Explorer view would not»; цена — [#3779](https://github.com/microsoft/vscode-docker/issues/3779) вью замедлилось с 0,5 с до >5 с; [#4259](https://github.com/microsoft/vscode-docker/issues/4259) `docker context ls` грузит CPU; [vscode-containers#540](https://github.com/microsoft/vscode-containers/issues/540) зависание из-за незакрытых труб. **Графиков CPU/памяти нет вообще** |
| **lazydocker** | **официальный Go SDK Engine API по unix-сокету**: `ContainerLogs(Follow)`, `ContainerStats(stream)`, `stdcopy.StdCopy`, тикеры 200 мс / 1 с | пересчёт CPU%/mem% из кумулятивных счётчиков; ASCII-графики | `attach` всё равно шеллится в `docker attach` (`// TODO: use SDK`); compose тоже |
| **Neovim-обёртки** | `:terminal` вокруг `lazydocker`, либо `plenary.job` → `docker --format json` | парсинг JSON от CLI | своего Docker-клиента в экосистеме нет вовсе — нет HTTP/UDS в Lua |

---

# Часть 15. (в) Пять идей «сильно проще», взятых у других

## Идея 1. Долгий процесс — это приёмник событий, а не поток байт

**У кого:** Tauri (`tauri-plugin-shell`), Emacs (filter/sentinel), Neovim
(`jobstart` + `on_stdout`/`on_exit`).

```rust
// Tauri, docs.rs/tauri-plugin-shell
Command::spawn() -> Result<(Receiver<CommandEvent>, CommandChild), Error>
enum CommandEvent { Stdout(Vec<u8>), Stderr(Vec<u8>), Error(String), Terminated(TerminatedPayload) }
```

Три хоста, разные языки, одна форма: **процесс отдаёт события, а не поток**.
Никакого `wasi:io`, никакого `poll`, никакого реактора в госте. У нас это
ложится на существующую событийную модель один в один:

```
process.spawn(owner, { program, args, cwd, env, stdin: piped })  -> process-id
process.write(process-id, bytes)
process.signal(process-id, sigint | sigterm | sigkill)
// события в гостя:
process-output { process, stream: stdout | stderr, bytes }
process-exit   { process, code }
```

Почему это проще нашей «модели 2» (гость со своим реактором): гость остаётся
чистым обработчиком событий; отмена — это `signal` плюс дроп владельца;
обратное давление — потолок в очереди хоста, а не `Ack` в госте. И это
закрывает разом задачу 1.2 (LSP-stdio), 4.2 (живой вывод), 5.2/5.4
(`docker events`, `docker logs -f`).

Оговорка, которую надо признать честно: `Content-Length` в задаче 1.2 гость
всё равно будет собирать сам из кусков. Emacs это делает
(`jsonrpc--process-filter` — стейтфул-парсер с буфером между вызовами), и
это ~60 строк. Приемлемо. **Но лучше — идея 2.**

## Идея 2. LSP — сервис хоста, а не работа плагина

**У кого:** Lapce (`StartLspServer` из wasm-плагина), Zed (плагин возвращает
`Command`, ядро спавнит), Neovim (`vim.lsp.rpc` в ядре), VS Code
(`vscode-languageclient` как обязательная библиотека), Helix (вообще конфиг).

**Пять из пяти.** Никто не заставляет плагин говорить `Content-Length`.

Для нас это значит развилку, и её надо вынести владельцу:

- **Вариант A:** у молфа нет редактора, LSP-клиент в ядре нужен ровно одному
  плагину — значит не кладём, даём `proc∞` (идея 1), плагин пишет обрамление
  сам. Просто для хоста, ~60 строк в плагине.
- **Вариант B (как Lapce):** кладём в хост `lsp.start(binary, args, cwd,
  document-selector) -> lsp-id`, `lsp.request/notify`, события
  `lsp-message`. Дорого один раз, зато любой языковой плагин потом
  тривиален, и обрамление/перезапуск/дедупликация серверов на worktree
  (требование 1.2, 1.7) решаются в одном месте, а не в каждом плагине.

Моя рекомендация — **A сейчас, B когда появится второй языковой плагин**.
Но `proc∞` нужен в любом случае.

## Идея 3. Скачать — это команда хосту, а не работа гостя

**У кого:** Zed (`download-file(url, path, gzip|gzip-tar|zip|uncompressed)`
плюс `make-file-executable`), и **отрицательный пример** — mason.nvim, где
нет хостового скачивания, и поэтому есть цепочка curl→wget→PowerShell,
цепочка tar→unzip→7z→peazip→WinRAR и **полное отсутствие проверки хеша**.

Наш `molf:download(url, dest, unpack, sha256?)` из `models.md` — правильный,
и он строго лучше Zed: у Zed `digest` есть в ассете релиза
(`github.wit:1-18`), но проверять его — забота расширения, и никто не
проверяет. Добавить надо **прогресс**: у Zed его нет, и это дыра
(`downloading` без процентов), а наше требование 1.1 его просит.

Форма прогресса — из Tauri: **выделенный упорядоченный канал**, а не общая
шина. У нас это событие `operation-progress { operation, done, total? }` с
темпом, ограниченным хостом (tmux ограничивает свои подписки одним разом в
секунду — разумный ориентир).

## Идея 4. Не парсить чужое — спрашивать машиночитаемое

**У кого:** `just --dump --dump-format json`, `mise tasks ls --json` /
`mise tasks deps --dot`, `gh auth token`, `docker ... --format json`,
`claude --output-format stream-json`.

**Отрицательные примеры, каждый с багом:** octo.nvim парсит текст
`gh auth status` → [#466](https://github.com/pwntester/octo.nvim/issues/466);
herdr и Orca парсят экран агента regex'ами → и оба независимо пришли к тому,
что хук агента приоритетнее regex'а, а regex — только fallback.

Прикладные следствия по задачам:

- 4.1: `justfile` и `mise.toml` **не парсим**;
- 2.1: сначала `gh auth token`, девайс-флоу — запасной путь;
- 5.1: `docker` CLI с `--format json`, а не сокет и не парсинг таблиц;
- 3.3: события агента должны приходить из **хука агента**, а не из нашего
  разбора экрана; у события должна быть метка свежести (Orca:
  `restoredUnconfirmed`, 30 минут до протухания).

## Идея 5. Снимок интерфейса — патчем, а не целиком

**У кого:** Raycast. React-reconciler → JSON-дерево → сравнение через
**JSON Patch** → патчи по JSON-RPC в нативный хост
([блог Raycast](https://www.raycast.com/blog/how-raycast-api-extensions-work)).

У нас (PL10, PL11) снимок целиком, ≤ 128 КиБ и ≤ 2000 узлов. Для панели
настроек это идеально. Для задачи 4.2 (2000 строк живого вывода с
автопрокруткой) и 5.4 (5000 строк логов) — это означает пересобирать и
гонять весь снимок на каждый чанк вывода. Патч превращает «перерисовать всё»
в «дописать три строки».

Цена: диффер на стороне SDK (у Raycast это reconciler) и применение патча в
окне. Оба — обозримая работа, и оба на стороне, где нам не жалко.

## Плюс три мелких, но бесплатных

**6. Idle-GC вместо ручного таймаута.** Требование 1.2 («закрыли последнюю
панель — сервер гасится через 60 с») — это буквально
`$env.config.plugin_gc` у Nushell: «automatically stops plugins that are not
actively in use after a period of time (by default, 10 seconds)», с
отключением через `GcDisabled`. Место этому — в хосте, в правилах владения
операцией, а не в каждом плагине.

**7. Гейт на видимость — не удобство, а средство выживания.** GitHub PR
extension полностью останавливает свой главный поллер, пока
`!vscode.window.state.focused`, и перезапускает с джиттером 15–60 с. Наше
требование 2.3 — правильное; значит `view-visible`/`view-hidden` обязаны
быть в событиях, и SDK должен делать этот гейт сам.

**8. Уборка эффектов — структурно, а не дисциплиной.** Obsidian просит
оборачивать всё в `registerEvent`/`registerInterval` и признаёт, что
песочницы у него нет; плагины текут таймерами. У нас владельцы эффектов и
`drop` ресурсов component model дают то же самое **бесплатно и надёжно**.
Это стоит записать как преимущество нашей модели, а не как данность.

---

# Часть 16. Чего из наших пяти задач не делает никто

Полезно знать, где мы впереди прецедента, — там мы будем изобретать, и там
риск.

| Требование | Кто-нибудь это делает? |
|---|---|
| 1.2 Плагин сам ведёт JSON-RPC по stdio с LSP | **никто** (5 из 5 — хост или библиотека) |
| 1.1 Скачивание с **прогрессом в процентах** внутри плагина | **никто**: Zed — только `downloading`, mason — свой UI поверх своего же curl, rust-analyzer — вообще отказался от скачивания |
| 1.1 Проверка sha256 скачанного | **почти никто**: у Zed `digest` есть в данных, но проверяет плагин; mason не проверяет вовсе; VS Code для расширений не даёт |
| 2.2 ETag / `If-None-Match` | **никто** из разобранных |
| 3.4 Живой хвост экрана сессии | herdr (`PaneRead`), Zellij (`get_pane_scrollback`, `PaneRenderReport`); VS Code **сознательно отказался** по производительности |
| 4.3 Настоящий DAG с «перезапустить упавшие» | **никто** из редакторов; это делают `just`/`mise`/`make` |
| 5.5 Графики CPU/памяти | VS Code Container Tools — **нет вообще**; lazydocker — ASCII; у нас это дёшево (`gpui-component/crates/ui/src/chart/`) |
| 5.1 Unix-сокет из плагина | только lazydocker (нативный Go), и тот частично шеллится; в wasm невозможно (нет AF_UNIX в WASI 0.2) |

Из восьми строк пять означают одно и то же: **наши задачи местами строже
реальности**. Это не повод их ослаблять — это повод проверить с владельцем,
какие из требований настоящие, а какие взяты «чтобы было потяжелее».

---

# Что я не проверял

Чтобы не выдать чужой пересказ за факт:

- **Zellij** — читал исходники локально (`zellij-org/zellij@a162323`, шеллоу-клон
  в scratchpad); мотивы перехода wasmtime→wasmi взяты из текста
  [PR #4449](https://github.com/zellij-org/zellij/pull/4449), своими замерами
  не проверялись.
- **Zed, VS Code** — читал исходники в `references/` (коммиты `8ee36b6` и
  `7d0a3d70`, оба от 2026-08-28).
- **Lapce** — читал копию плагинной подсистемы, лежавшую в scratchpad
  (`scratchpad/lapce/*.rs`); версию Lapce, из которой она снята, не
  устанавливал.
- **Nushell** — читал копию `nu-plugin`-протокола в scratchpad
  (`scratchpad/nu/proto.rs`); версию не фиксировал.
- **Orca, herdr** — читал локально, но **чужими глазами** (подагент), сам
  файлы не открывал; цитаты строк не перепроверял.
- **mason.nvim, octo.nvim, overseer.nvim, lazydocker, rust-analyzer,
  vscode-pull-request-github, vscode-containers, gh-dash, just, mise, Helix,
  Raycast, Obsidian, Tauri, Emacs, tmux** — по сети, чужими глазами; ссылки
  приложены, но я лично открывал только часть из них.
- **Никаких замеров не делал.** Всё, что здесь про производительность
  (стоимость вызова через границу, размер снимка, темп событий) — это цитаты
  чужих утверждений или рассуждение, а не число. Прежде чем опираться на
  идею 5 (патчи вместо снимков) или на «терминал как сервис», надо мерить
  своим спайком.
- **`wasi:http` не проверял** — ни собираемость, ни поведение потокового
  тела в нашем стенде. Это повторение оговорки из брифа, и она в силе.
