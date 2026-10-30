# Референсы

> Ссылки на `research/`, `requirements/` и `decisions.md` с номерами до D78
> ведут в ветку `archive/v1-full`; в рабочем дереве их нет, и ссылки там не
> открываются.

В `references/` лежат клоны девяти проектов, на которые molf смотрит, и
бинарники закрытого tern. Это не зависимости, не вендоринг и не источник
для копипасты — это материал для чтения.

**Как этим пользоваться.** Референс показывает, какие задачи вообще возникают в
подсистеме и какой ценой их решали другие. Он не говорит, как надо делать в
molf: у нас другой план — минимальное ядро и постепенное расширение, а
большинство этих проектов давно выросли за эту точку.

Порядок работы с подсистемой:

1. Сформулировать, что нужно нам, в объёме сегодняшней задачи.
2. Посмотреть, как это устроено в референсах, и на какие грабли там наступили.
3. **Придумать свой вариант и сравнить.** Часто более простое решение лучше:
   у нас нет ни их истории, ни их обязательств перед пользователями.
4. Если чужое решение действительно лучше — взять идею, а не структуру файлов.

Референсы read-only. Внутри `references/` ничего не правим и не коммитим —
там собственные git-репозитории, `.gitignore` исключает всю папку.

## Куда идти за чем

| Задача | Смотреть |
|---|---|
| Дерево файлов, иконки, форматы просмотра | `references/zed/crates/{project_panel,file_icons,markdown_preview,image_viewer}/`; разбор границ переноса — `research/file-browser/log.md` |
| Панели, вкладки, сплиты, второе окно | `references/zed/crates/workspace/` |
| Терминал внутри GPUI-приложения | `references/zed/crates/{terminal,terminal_view}/` |
| Сам GPUI | `references/zed/crates/gpui/` |
| Архитектура GPUI-приложения с терминалом | `references/paneflow/ARCHITECTURE.md` |
| Раскладка панелей, N-арное дерево | `references/paneflow/src-app/src/layout/` |
| Перехват агентских CLI, хуки состояния | `references/paneflow/crates/paneflow-{shim,ai-hook}/` |
| Движок терминала | `references/alacritty/alacritty_terminal/`, `references/ghostty/src/terminal/`; выбран `libghostty-vt`, см. [D13](decisions.md#d13--движок-терминала--libghostty-vt-вендоренный-и-собираемый-zigом) |
| C API libghostty-vt и рабочие примеры к нему | `references/ghostty/include/ghostty/vt/`, `references/ghostty/example/c-vt-*` |
| Отрисовка терминала на GPUI | `references/paneflow/src-app/src/terminal/element/`, `references/zed/crates/terminal_view/src/terminal_element.rs` |
| Обвязка libghostty-vt из Rust: сессия, ввод, снимок кадра | `references/paneflow/crates/paneflow-terminal-ghostty/`, `references/herdr/src/ghostty/` |
| Отдача сессии наружу диффом кадров | `references/herdr/src/protocol/render_ansi.rs`, `references/herdr/src/server/render_stream.rs` |
| Система плагинов, права, супервизия воркеров | `references/orca/src/{main,shared}/plugins/` |
| Манифест плагина без SDK, панель как PTY-команда | `references/herdr/docs/next/website/src/content/docs/plugins.mdx` |
| Socket API, статусы агентов, ожидание блокировки | `references/herdr/docs/next/api/herdr-api.schema.json` |
| Восстановление сессий | `references/herdr/src/persist/`, `references/herdr/src/agent_resume.rs` |
| Голосовой ввод, нарезка аудио, каталог моделей | `references/orca/src/main/speech/` |
| Зрелые решения общего назначения: вкладки, плавающие окна, настройки, вклады расширений | `references/vscode/` — см. раздел ниже |
| Готовые виджеты и примитивы для GPUI | `references/gpui-component/crates/{base,ui}/` (в GPUI Kit — `crates/{base,component}/`) |
| Скриптовый слой: плагин со своим UI без WebView | `references/gpui-component/crates/shell/`, `docs/gpui-shell.md` |
| Агент не через pty: stream-json Claude Code, app-server Codex, ACP | `references/zeron/crates/harness/src/`, `docs/research/{harness,acp}.md` |
| Лента разговора на GPUI: виртуализация, стриминг markdown, прилипание к низу | `references/zeron/crates/ui/src/{markdown/,transcript.rs}`, `docs/research/mugen-pretext.md` |
| Ядро мобильного клиента на Rust через UniFFI | `references/zeron/crates/mobile/` |
| Демон, переживающий обновление; статус программ через OSC 7501; CLI для скриптов; ACP-чаты; один Rust-UI на всех платформах | `references/tern/` (только бинарники) — см. [раздел ниже](#tern--закрытый-конкурент-разобранный-по-бинарнику) |

## Как получить клоны

Клонов в репозитории нет — они качаются локально, `--depth 1`:

```sh
mkdir -p references && cd references
git clone --depth 1 https://github.com/zed-industries/zed
git clone --depth 1 https://github.com/microsoft/vscode
git clone --depth 1 https://github.com/ArthurDEV44/paneflow
git clone --depth 1 https://github.com/stablyai/orca
git clone --depth 1 https://github.com/herdrdev/herdr
git clone --depth 1 https://github.com/longbridge/gpui-kit gpui-component
git clone --depth 1 https://github.com/ghostty-org/ghostty
git clone --depth 1 https://github.com/alacritty/alacritty
git clone --depth 1 https://github.com/zeronsh/zeron
```

Обновлять: `git -C <repo> fetch --depth 1 && git -C <repo> reset --hard origin/HEAD`.

Состояние, на котором писался этот разбор (2026-08-28):

| Репозиторий | Версия | Коммит | Размер |
|---|---|---|---|
| `paneflow/` | 0.9.0 | `c8d2a41` | 92 MB |
| `orca/` | 1.4.178-rc.2 | `94e75866` | 301 MB |
| `herdr/` | 0.8.2 | `7b675f4` | 53 MB |
| `zed/` | — | `8ee36b6` | 118 MB |
| `vscode/` | 1.136.0 | `7d0a3d70` | 363 MB |
| `gpui-component/` | 0.58.0 | `14ba786` | 26 MB |
| `ghostty/` | — | `76e568b` | 140 MB |
| `alacritty/` | — | `ede2ac1` | 51 MB |
| `zeron/` (добавлен 2026-10-11) | — | `40091d4` | 122 MB |

---

## paneflow — самый близкий референс

`references/paneflow/` · 204k строк Rust · GPUI · один автор, ~1160 коммитов

Ближе всего к тому, что нужно molf: нативный терминальный воркспейс для
кодинг-агентов, GPU-рендеринг, панели, статусы агентов, никакого Electron.
Как будто взяли вижен molf и остановились на две трети пути.

**На что обратить внимание:**

- Разделение на GUI-крейт и GPU-free крейты. Всё, что живёт вне окна — shim,
  hook, IPC-мост, инсталлер — не линкует GPUI вообще. Дисциплина, которая
  дёшево стоит в начале и дорого вводится потом.
- **PATH-shim, оборачивающий 16 агентских CLI**, чтобы наблюдать их жизненный
  цикл. Агента не надо патчить — его надо перехватить на PATH.
- Хук-бинарник, который агенты вызывают, чтобы отчитаться о событиях сессии
  через IPC. Ответ на вопрос «откуда хост узнаёт, что агент заблокирован».
- JSON-RPC 2.0 на локальном сокете: права `0600` плюс проверка `SO_PEERCRED`.
- N-арное дерево раскладки вместо бинарных сплитов — при делении на три части
  бинарное дерево даёт кривые пропорции.
- Батчер репейнтов на 4 мс и push-события вместо поллинга: поллинг сайдбара
  раз в 500 мс давал им 6–8 лишних перерисовок в секунду.
- **Единственный референс, который делает ровно нашу связку: GPUI поверх
  `libghostty-vt`.** Свой `Element` вместо дерева элементов, двухфазное
  `begin/end_update` (замок над терминалом держится только на первой фазе),
  три состояния грязи с проходом по грязным строкам, кадр как `Arc<[Cell]>`,
  слияние фоновых прямоугольников по горизонтали и вертикали, `SharedString`
  в текстовых ранах ради refcount вместо копии, блочные символы квадами.
  Кодирование клавиш отдано движку и укладывается в 273 строки. Разбор с
  цифрами — в [`research/terminal-engine/log.md`](../research/terminal-engine/log.md), п. 10.
  Читать это как список проверенных чужих приёмов, а не как проект нашего
  рендерера: у них терминал сидит в панели и никуда не уезжает, у нас вкладка
  переезжает между окнами, живёт без окна и однажды поедет на телефон.

**Где споткнулись:**

- ~~Сохранение сессии отложили как «слишком сложно» и потеряли всю работу при
  первом же рестарте. Самый дорогой урок из всего набора.~~ **Неверно,
  проверено 2026-08-31 по тому же клону:** `src-app/src/app/session.rs` —
  1662 строки, debounce 150 мс, temp+rename, бэкапы повреждённого файла,
  схема v2 с миграцией; `session.json` есть в их CHANGELOG с 0.5.9
  (18 июня 2026). Не сохраняется только скроллбэк. Читать эту папку стоит
  ровно наоборот — как готовый разбор того, где и когда писать состояние.
- Плагинов нет вообще, расширяемость — только мост между панелями. Ровно та
  дыра, ради которой существует molf.
- Голоса и удалённого доступа нет.
- `libghostty-vt` статически слинкован и объявлен единственным движком без
  фолбэка — Zig в сборочном пайплайне ради движка терминала.
- Сидят на **своём пине форка GPUI** от Zed, а не на релизе с crates.io.
  Показательно: опубликованной версии не хватило.

**Куда смотреть:**

- `ARCHITECTURE.md` — модель потоков, разбивка на крейты, схема IPC. Читать первым.
- `src-app/src/layout/`, `src-app/src/pane.rs` — раскладка и панели.
- `crates/paneflow-shim/` — перехват агентских CLI через PATH.
- `crates/paneflow-ai-hook/` — как агент сообщает о своём состоянии.
- `crates/paneflow-terminal-ghostty/` — безопасная обёртка над движком терминала.
- `src-app/src/ipc.rs` — сервер JSON-RPC.

---

## orca — каталог задач, о которых на старте не думаешь

`references/orca/` · ~16.5k файлов TS · Electron · 300 зависимостей

Делает уже всё, что нужно, и даже больше. Ценность не в коде на TypeScript, а в
том, что здесь видно полный список проблем, которые возникают, когда доводишь
подсистему до конца.

**На что обратить внимание:**

- **Система плагинов как эталон полноты.** `src/main/plugins/` — 109 файлов,
  `src/shared/plugins/` — 40. Законченный дизайн класса VSCode; его файловая
  структура читается как список требований. Именно как список, а не как план —
  повторять эту раскладку в molf незачем.
- Модель прав: закрытый набор из семи, человекочитаемая строка на каждое право
  для диалога согласия, и **канонический отпечаток набора прав** — при
  переформатировании манифеста согласие не сбрасывается, при изменении прав
  сбрасывается обязательно.
- Голосовой ввод: нарезка аудио на чанки, каталог моделей, удаление моделей,
  локальный воркер плюс облачная транскрипция.
- Вынос панели во второе окно — работает, `src/renderer/popout.html`.
- Мобильный компаньон и релей.

**Где споткнулись:**

- Монолит на Electron и TypeScript. Главная причина, по которой пишется
  molf: нельзя запустить в минимальном виде, тянет за собой браузер.
- Размер и связность: 300 зависимостей, 439 модулей в `src/main`, интеграции
  с полутора десятками агентов — это работа команды. **Не пытаться догонять
  по фичам.**

**Куда смотреть:**

- `src/shared/plugins/plugin-capabilities.ts` — модель прав и отпечаток согласия.
  Самый ценный файл во всём наборе референсов.
- `src/shared/plugins/plugin-manifest.ts` — схема манифеста, `contributes`, лимиты.
- `src/main/plugins/plugin-worker-*.ts` — супервизия воркеров: пул слотов, цикл
  рестарта, бюджет времени на запуск.
- `src/main/plugins/plugin-panel-*.ts` — мост панели: admission control, бюджет
  сообщений, guard на навигацию.
- `src/main/plugins/plugin-install-*.ts`, `plugin-kill-list-*.ts` — провенанс,
  lockfile, хеш содержимого, отзыв скомпрометированного плагина.
- `src/main/speech/` — голос: `stt-worker.ts`, `stt-offline-audio-chunker.ts`,
  `openai-transcription-client.ts`, `model-catalog.ts`.
- `src/renderer/popout.html` — вынос во второе окно.

---

## herdr — минимализм и дешёвая модель расширения

`references/herdr/` · 229k строк Rust · ratatui, TUI в терминале

Противоположный полюс от orca: один бинарник, никакого Electron, работает
в том терминале, который уже открыт.

**На что обратить внимание:**

- **Модель плагинов без SDK.** Манифест `herdr-plugin.toml` плюс argv-команда
  на любом языке; обратный вызов через `HERDR_BIN_PATH`. Принцип: «весь CLI и
  есть API плагина». Дёшево и работает.
- Панель как PTY-команда: `[[panes]]` с `command` и `placement`. Половина
  полезных панелей укладывается сюда без единой новой абстракции в хосте.
- Обработчики ссылок по regex — `[[link_handlers]]`.
- Гейт `min_herdr_version`: хост отказывается ставить плагин, который просит
  API новее текущего бинарника.
- Честность про безопасность: в документации прямо сказано, что плагин — это
  обычный код с правами пользователя, и перед установкой показывается превью
  команд.
- Socket API с JSON-схемой, статусами агентов и `agent.wait` — ожидание, пока
  агент действительно заблокируется, а не «подожди 30 секунд».
- Фоновый сервер, detach/reattach, именованные сессии, восстановление раскладки.

**Где споткнулись:**

- Чисто консольный интерфейс. У molf другой вижен — GPU-рендеринг и оконная
  модель.
- Расширять функционал сложно: плагин может запускать команды и рисовать в PTY,
  но не может дать свой интерфейс.
- Удалённый доступ только через SSH тонким клиентом. Веб-клиента и телефона нет.

**Куда смотреть:**

- `docs/next/website/src/content/docs/plugins.mdx` — манифест и модель плагинов.
- `docs/next/website/src/content/docs/socket-api.mdx` + `docs/next/api/herdr-api.schema.json`
  — что вообще должен уметь socket API.
- `src/server/headless.rs`, `src/protocol/render_ansi.rs` — как отдавать сессию
  наружу без GUI.
- `src/agent_resume.rs`, `src/persist/` — восстановление сессий агентов.
- `src/app/api/plugins/` — реализация хоста плагинов на Rust.

---

## zed — сам GPUI и урок про границы расширений

`references/zed/` · `crates/gpui/` — тот самый фреймворк

Два разных повода заглядывать, и их не надо путать.

**На что обратить внимание:**

- `crates/gpui/` — фреймворк, на котором будет molf. Начинать с
  `crates/gpui/examples/` и `crates/gpui/README.md`.
- `crates/workspace/` — панели, вкладки, сплиты, доки. Прямой референс для
  оконной модели molf, см. [`requirements/windowing.md`](requirements/windowing.md).
- `crates/terminal/`, `crates/terminal_view/` — как терминал живёт внутри
  GPUI-приложения: PTY, обработка ввода, отрисовка сетки.
- **Урок про плагины.** Расширения Zed — WASM в песочнице wasmtime, с нулевым
  доступом к GPUI: ни GPU-контекста, ни дерева элементов, ни хендла окна.
  Поэтому свою панель добавить нельзя. Открытый RFC #53403 предлагает выход:
  не отдавать рендерер, а сделать декларативный протокол — плагин описывает
  интерфейс данными, хост рисует нативно.

**Где споткнулись:**

- Опубликованные на crates.io версии GPUI отстают от HEAD, обещаний по
  стабильности API нет, ломающие изменения между минорами — норма. Решить
  заранее: git-пин или вендоринг. Paneflow ушёл в свой форк, и это показательно.
- Drag-and-drop вкладок живёт внутри одного окна (`drag_over::<DraggedTab>` в
  `crates/workspace/src/pane.rs`); перетаскивания вкладки в другое окно нет.
  Для molf это ключевое требование, значит — свой механизм и спайк.
- Сам Zed — редактор, а не терминальный воркспейс. Брать архитектуру целиком
  смысла нет.

**Куда смотреть:**

- `crates/gpui/` — фреймворк, примеры, README.
- `crates/workspace/src/pane.rs` — вкладки, дроп-зоны, сплиты.
- `crates/terminal/`, `crates/terminal_view/` — терминал на GPUI.
- `crates/extension/`, `crates/extension_host/` — WASM-песочница расширений и
  где проходит её граница.

---

## vscode — образцовый референс общего назначения

`references/vscode/` · 1.136.0 · TypeScript

Вместе с zed — самый качественный материал в наборе. Сюда ходят не за
архитектурой: это Electron-приложение на TypeScript, то есть ровно то, чем
molf быть не хочет. Ходят за поведением — за тем, как устроены вещи, которые
отполировали на миллионах пользователей за десять лет. Что происходит, когда
вкладку тащат мимо цели. Куда уходит фокус, когда закрыли последнюю вкладку
группы. Где заканчивается настройка и начинается расширение. Такие вопросы
всплывают в любой подсистеме, и здесь на них есть продуманный ответ.

**На что обратить внимание:**

- **Группы редакторов и вкладки.** Перетаскивание внутри группы, между
  группами и за пределы окна; дроп-зоны и сплит по краю; восстановление
  закрытой вкладки. Отдельная деталь — полоса вкладок существует в четырёх
  режимах (одна вкладка, много, многострочная, без вкладок), и каждый режим —
  свой контрол за общим интерфейсом.
- **Плавающие окна.** Редактор выносится в отдельное окно, и это не попап:
  окно получает свою часть воркспейса со своими группами и вкладками.
- **`grid` и `splitview`** в `src/vs/base/` — реализация N-арной сетки с
  пропорциональным ресайзом, минимальными размерами и сериализацией,
  написанная независимо от продукта.
- **Модель настроек.** Реестр, где каждая настройка объявлена со схемой и
  описанием; слои умолчаний, пользователя и рабочей области; `when`-контексты
  у команд и клавиш; полностью переназначаемый keymap. Эталон того, как
  кастомизация делается системно, а не приделывается к каждой фиче отдельно.
- **Contribution points.** Расширение объявляет свои вклады декларативно в
  манифесте, а не кодом, поэтому хост знает о них до того, как расширение
  вообще запущено.
- **Граница расширения.** Extension host — отдельный процесс без доступа к DOM
  основного интерфейса. Расширение не рисует интерфейс, оно вносит вклад в
  предусмотренные места.
- **Терминал.** Вкладки терминалов, сплиты, терминал как полноценная вкладка
  в группе редакторов, отсоединённые терминалы, восстановление после
  перезапуска.

**Где споткнулись:**

- Electron и TypeScript, кодовая база на десятки тысяч файлов — продукт для
  всех и на все случаи. Список фич и настроек оттуда читается как каталог
  задач, а не как план.
- Десять лет обратной совместимости: часть решений объясняется историей
  публичного API, а не тем, что так лучше. Прежде чем повторять, стоит
  спросить, не наследие ли это.

**Куда смотреть:**

- `src/vs/workbench/browser/parts/editor/` — вкладки и группы:
  `editorTabsControl.ts` и его четыре реализации, `editorDropTarget.ts`,
  `editorGroupView.ts`, `editorPart.ts`, `auxiliaryEditorPart.ts`.
- `src/vs/workbench/services/auxiliaryWindow/browser/auxiliaryWindowService.ts`
  — жизненный цикл вынесенного окна.
- `src/vs/workbench/services/editor/common/editorGroupsService.ts` — операции
  над группами: создать, разделить, перенести, слить.
- `src/vs/base/browser/ui/grid/gridview.ts`, `src/vs/base/browser/ui/splitview/splitview.ts`
  — сетка и ресайз.
- `src/vs/platform/configuration/common/configurationRegistry.ts` — реестр
  настроек и их слои.
- `src/vs/platform/keybinding/common/keybindingsRegistry.ts`,
  `src/vs/platform/actions/common/menuService.ts` — клавиши, команды, меню и
  `when`-контексты.
- `src/vs/workbench/api/` — поверхность API расширений;
  `src/vs/workbench/services/extensions/common/` — жизненный цикл extension host.
- `src/vs/workbench/contrib/terminal/browser/` — терминал внутри воркспейса.

---

## gpui-component — виджеты, база и скриптовый слой для GPUI

> 2026-10-09: репозиторий переименован в `longbridge/gpui-kit` (GPUI Kit),
> molf на нём с D166. Клон ниже описан на `14ba786`; `crates/ui/` там
> теперь `crates/component/`, сверху — `crates/kit/`.

`references/gpui-component/` · 0.58.0

Библиотека от Longbridge поверх GPUI, из которой сейчас интересны три разных
слоя, и их не надо смешивать.

**`crates/base/` и `crates/ui/` — примитивы и виджеты.**

- `base` — поведение без визуального стиля: `Button::new("save")` не рисует ни
  фона, ни паддинга, и это контракт API, а не недоделка. Стиль пишет приложение.
- `ui` — готовые виджеты поверх этого: таблицы, деревья, док-раскладки, поля
  ввода. Экономит месяцы, если понадобятся нативные панели сложнее стандартных
  примитивов GPUI.

**`crates/shell/` — `gpui-shell`, кандидат на скриптовый слой.**
Документация: <https://gpui-kit.com/shell/> ·
спецификация в клоне: `docs/gpui-shell.md`.

Прямо заявленная цель — сделать GPUI-приложение расширяемым на JavaScript,
причём **без WebView, DOM, HTML/CSS и Node.js**. Скрипт ничего не рисует: он
описывает интерфейс, а Rust проигрывает это описание в настоящие GPUI-элементы
через тот же GPU-рендерер. То есть это ровно тот подход, который в Zed пока
только предложен в RFC #53403 — декларативный протокол вместо доступа к
рендереру, — но здесь он уже запускается.

Почему это интересно molf:

- Плагин может дать свой интерфейс — та самая дыра, из-за которой не подходят
  ни herdr (PTY-панели), ни Zed (WASM без доступа к UI).
- QuickJS как VM, hot reload, `check` без запуска окна, генерация `gpui.d.ts` —
  цикл разработки плагина без пересборки хоста.
- Система прав уже есть: доступ к `fs`, `localStorage`, буферу обмена,
  `process`, HTTP, TCP, WebSocket выдаётся по capability. Это тот же вопрос,
  который в orca решён отпечатком набора прав.
- Рантайм плагинов (манифесты, discovery, изоляция политик, load/unload) —
  построен.

Что честно сказано авторами и что нужно проверять спайком:

> «GPUI Shell is experimental. Scripting interfaces, Standard Runtime
> compatibility, capability semantics and module behavior may change between
> minor releases.» · крейт на milestone M0 — «a feasibility baseline, not a
> stable interface».

- Регистрация вкладов, UI авторизации, упаковка и распространение — не сделаны.
- CLI не использует `PluginManager`, то есть end-to-end сегодня работает
  standalone-путь, а не путь «плагин внутри хоста».
- Панели: `dock.rs` готов в Rust, но биндинга для скрипта ещё нет.

Итого: это **один из вариантов**, который рассматриваем, когда дойдём до
вопроса «на чём делать интерфейс плагинов». Другие варианты в этом же наборе —
argv-модель herdr (дёшево, но без своего UI) и WASM-песочница Zed (изоляция
есть, UI нет). Решения нет, и до оконной модели этот вопрос не поднимается.

**`crates/webview/` — про webview.**

> Из `crates/webview/README.md`, дословно:
> «This still a experimental with limited features» ·
> «The WebView will render on top of the GPUI window, any GPUI elements behind
> the WebView bounds will be covered» ·
> **«Only supports macOS and Windows currently»**

Разработка molf идёт на Linux, так что на этот крейт рассчитывать нельзя.
Нужен ли webview вообще — вопрос пока не поднимается.

**Куда смотреть:**

- `crates/shell/README.md` и `docs/gpui-shell.md` — скриптовый слой целиком.
- `examples/js_todolist/` — работающее приложение на нём.
- `crates/base/`, `crates/ui/` — примитивы и виджеты.
- `docs/ARCHITECTURE.md`, `docs/STYLING-AND-MOTION.md` — шов `gpui-base` и
  токены темы.

---

## ghostty — движок терминала, который выбрал paneflow

`references/ghostty/` · Zig

Paneflow статически линкует `libghostty-vt` и объявляет его единственным движком
без фолбэка. Смотреть, чтобы понять, что даёт этот выбор и чего он стоит.

- **Плюс:** качество эмуляции, скорость, покрытие протоколов (kitty graphics,
  синхронизированный вывод).
- **Минус:** Zig в сборочном пайплайне, FFI-обвязка, пин статического архива на
  каждую целевую платформу.
- Смотреть: `src/terminal/` — сам VT-движок.

## alacritty — альтернатива на чистом Rust

`references/alacritty/`

Крейт `alacritty_terminal` — VT-парсер и модель сетки на чистом Rust, который
использует Zed и с которого paneflow начинал, прежде чем уйти на Ghostty.

- **Плюс:** чистый Rust, простой пайплайн, проверен Zed в проде.
- **Минус:** меньше возможностей, чем у Ghostty.
- Разумный старт для molf: сначала `alacritty_terminal`, миграция на
  `libghostty-vt` позже, если упрёмся. Обратный порядок дороже.
- Смотреть: `alacritty_terminal/src/` — `term/`, `grid/`, интеграция с `vte`.

---

## zeron — пульт агентов на GPUI, без терминала в центре

`references/zeron/` · Rust + GPUI (свой форк `zeronsh/zui`), MIT ·
сайт [zeron.sh](https://zeron.sh/)

Самый близкий по стеку сосед после paneflow, но с другим центром тяжести:
главное окно — не терминал, а **разговор с агентом**. Claude Code, Codex,
Cursor, OpenCode, Pi и ACP-агенты запускаются как подпроцессы со
структурированным протоколом (stream-json, JSON-RPC), а UI рисует ленту,
композер, дифф и пулл-реквесты. Терминал есть, но вспомогательный
(`alacritty_terminal` + `portable-pty`, внизу под лентой).

**На что обратить внимание:**

- **Один бинарник, с окном или без.** `zeron` поднимает движок в процессе и
  тут же отдаёт его на локальный порт; `zeron headless` — только движок, для
  VPS. Тот же типизированный RPC и в процессе, и через сокет — «граница
  остаётся честной». Ровно наш вопрос «демон отдельно от окна», решённый
  иначе: у нас демон всегда отдельный.
- **Harness-слой** (`crates/harness/`): как разговаривать с каждым агентским
  CLI без pty — права, вопросы пользователю, steering посреди хода,
  возобновление. Материал для «чата поверх pty» (D161): там видно, что даёт
  родной протокол и чего лишается pty-путь.
- **Лента на GPUI** (`crates/ui/src/markdown/`, `docs/research/mugen-pretext.md`):
  строка = блок markdown, а не сообщение; инкрементальный разбор хвоста при
  стриминге; пружина «прилипания к низу», которую прерывает только ввод
  пользователя.
- **Мобильный клиент** (`crates/mobile/`): ядро на Rust через UniFFI, платформа
  только рисует и ловит жесты. Альтернатива нашему Kotlin-клиенту поверх
  протокола.
- **Синхронизация между машинами** через Loro CRDT и Cloudflare Durable
  Objects; по умолчанию всё локально, вход в аккаунт — явный выбор.
- Большая папка `docs/` с замерами производительности (`performance-*.md`) и
  исследованиями по GPUI — полезно читать, когда что-то тормозит.

**Где споткнулись / чем не подходит:**

- Агент без терминала — это ставка на протоколы чужих CLI: у каждого свой,
  они меняются, и на каждый нужен свой адаптер (`docs/research/cursor-*`
  — истории инцидентов). У molf агент живёт в pty и работает любой.
- Синхронизация тянет облачную часть на TypeScript (`edge/`) и аккаунты
  WorkOS — не наш масштаб.
- Объём: ~450k строк Rust, много анимаций и полировки — образец того, куда
  вырастает такой продукт, а не того, с чего начинать.

---

## tern — закрытый конкурент, разобранный по бинарнику

`references/tern/` · Tern 0.9.5 (`2863c37`) от Stencil ([stencil.so](https://stencil.so)),
закрытая бета со входом через аккаунт · исходников нет, лежат только
`Tern-0.9.5-linux-x86_64.tar.gz` (бинарник 178 МБ) и
`Tern-0.9.5-android-arm64.apk` (61 МБ) · разобран 2026-10-20

Ближайший по замыслу конкурент: нативный терминал для агентов на Rust, один
бинарник, демон держит панели, телефон, удалённые хосты. Но вырос в продукт
огромной поверхности — свой UI-фреймворк, браузер, редактор, ноутбуки,
собственный агент и ассистентка.

**Как читался.** Пути к исходникам в бинарнике стёрты, символов нет. Материал
— строки бинарников, `tern --help` и `--help` всех подкоманд (запускались с
`HOME` во временном каталоге, без окна и сети), встроенный в бинарник
CHANGELOG версий 0.1–0.9.5 (~176 КБ), вшитый целиком `settings.rs` с
`///`-комментариями, скрипты shell integration и systemd-юниты, манифест и
`classes.dex` из APK. Ниже «факт» — видно в строках или тексте самого tern,
«вывод» — наше заключение из них. Повторить:

```sh
tar xzf references/tern/Tern-0.9.5-linux-x86_64.tar.gz -C /tmp/tern
strings -n 6 /tmp/tern/tern/tern > /tmp/tern/lin.txt
grep -n '^## 0\.' /tmp/tern/lin.txt   # начало встроенного CHANGELOG
```

### Стек

| | tern | molf |
|---|---|---|
| UI | свой фреймворк Stencil (`stencil_ui`, `stencil_css`, `stencil_gfx`, `stencil_text`, `stencil_kit`, `stencil_window`, `stencil_devtools`): дерево элементов со стилями на CSS, горячая перезагрузка стилей (`tern ctl css reload`), Chrome-подобные DevTools по F12 для собственного интерфейса (факт) | GPUI |
| Рендер | wgpu (Vulkan, GL, Metal, DX12) или рендер на процессоре; `WGPU_BACKEND`, `STENCIL_GPU=high-performance\|low-power\|cpu`, при зависании GPU предлагает перезапуск без него (факт) | GPUI |
| Платформа | без winit: X11 через свой xcb, Wayland, xkbcommon, EGL, Vulkan, pulse, PAM, webkit2gtk подгружаются через dlopen; в NEEDED только libc и libstdc++ (факт) | GPUI |
| VT-движок | почти наверняка свой (`stencil_term`: `pty_parse`, `reflow`, `scrollback_pack`, `screen_snapshot`, `kitty_image_decode`); vte, alacritty, termwiz, ghostty в строках нет (вывод, сильный) | libghostty-vt |
| Android, iOS, веб | один и тот же Rust-UI: Android через `NativeActivity` + wgpu, iOS/iPad, wasm/WebGPU (`tern web serve`) (факт) | Kotlin-клиент поверх Rust-ядра, iOS в плане |
| Скрипты | Luau через mlua, плагины работают в демоне (факт) | нет |
| Сеть | QUIC на UDP 8376, iroh (relay `iroh.stencil.so`, pkarr, пробой NAT, NAT-PMP/PCP/UPnP), rustls, Tailscale (факт) | системный ssh + `molf-server proxy`; телефон — TCP со взаимным TLS |
| Хранение | SQLite (`stencil_sqlite`) и блобы scrollback на диске (факт) | — |
| Шрифты | fontconfig, шейпинг свой (вывод) | GPUI |
| i18n | нет: ни fluent, ни gettext, ни каталогов (вывод) | каталоги `.ftl` и гейт |
| Медиа | dav1d/rav1d — AV1 для анимированных картинок и медиа-блоков (вывод) | — |

**CSS-движок свой.** Servo, Stylo, cssparser, lightningcss, html5ever,
Blitz, Taffy, Yoga, accesskit в бинарнике нет; совпадения по `blitz`, `yoga`,
`stylo` — шум из имён иконок файлов (`mi-stackblitz`, `md-yoga`).
Единственный сторонний CSS-крейт — `simplecss`, его тянет `usvg`/`resvg` для
стилей внутри SVG. Разбор — `stencil_css` («unknown property», «unsupported
at-rule `@…`»); каскад, раскладка и порядок отрисовки — `stencil_ui`
(`order_build`, `order_patch`, `order_replay`, `display_list`, `paint_order`,
`event_dispatch`); растеризация — `stencil_gfx` (слои, `backdrops`, учёт
повреждённых областей, атлас глифов) (факт). По вшитым стилям движок умеет
CSS-переменные (~14 тыс. `var(--`), `@keyframes`, `@media`,
`backdrop-filter`, `mix-blend-mode`, grid, flex, `position`, `text-wrap`,
`content-visibility: auto`, `overflow-anchor`, свои свойства `-stencil-*`,
селекторы по атрибутам, `::before`/`::after` (вывод). Это не браузер, а
UI-движок на подмножестве CSS; ближайший аналог по идее — Blitz/Dioxus
Native, только у tern всё своё.

**Kitty под капотом нет, но tern выдаёт себя за kitty.** Код kitty не
встроен: события kitty-протоколов логирует `stencil_term`, а kitty написан на
Python и C и библиотекой не задуман. Взяты: скрипты shell integration почти
дословно (`KITTY_SHELL_INTEGRATION`, `KITTY_BASH_INJECT`, `_ksi_*`; kitty
под GPLv3), `TERM=xterm-kitty` (отсюда фикс «Colors work over ssh» — tern
копирует terminfo на хосты), kitty graphics с анимацией и передачей файлов,
kitty keyboard, совместимость с `kitten ssh`, пресет клавиш с `kitty_mod`.
Смысл — программы, проверяющие `TERM` или `KITTY_*`, включают kitty-протоколы
без отдельной поддержки tern.

### Как устроено

- **Демон** (`tern daemon --socket`, `TERN_DAEMON_SOCKET`) держит панели;
  окна, CLI, `tern remote serve` и `tern web serve` — его клиенты. Формат
  протокола (serde, `daemon_handshake`) не опознан (факт).
- **Обновление без потери программ**: «restarting the session daemon hands its
  panes to the new version in place»; строки «cannot keep the daemon's
  descriptors open», «cannot decode the daemon handoff» (факт). Разобрано
  по дизассемблеру 2026-10-22: это `execve` на месте, pid тот же — демон
  пишет `<socket>.handoff` (метка `TDH1`: панели с мастером и pid, сокет,
  замок, экраны и scrollback), снимает `CLOEXEC` с мастеров, сокета и
  замка и запускает себя с `daemon --handoff <файл>`; `SCM_RIGHTS`,
  memfd и subreaper нет. Запасной путь — `<socket>.state` (`TDS9`) раз в
  ~10 с: раскладка, папки, сжатый scrollback; после `kill -9` демона
  программы умирают, панели возвращаются со старым выводом и свежей
  оболочкой (проверено вживую в песочнице). На Windows передачи нет.
- **Scrollback** (комментарий к `scrollback_lines`, факт): по умолчанию
  200 000 строк; последние несколько сотен — как есть, остальное — сжатыми
  страницами по 128 строк, и в демоне, и в окне; на диск — последние 2 MiB
  сжатой истории на панель, 64 MiB всего, при переполнении режутся самые
  большие; освобождение по `ESC[3J` и Clear. После падения демона экраны и
  история возвращаются, omp перезапускается через `--resume`.
- **Shell integration** — переделка kitty: OSC 133 A/B/C/D, OSC 7, OSC 2,
  форма курсора; флаги отключения по группам; защита от алиасов и экзотических
  опций zsh; `ssh` в оболочке подменён функцией, которая копирует terminfo и
  пробрасывает `COLORTERM`/`TERM_PROGRAM` (факт). Сверху — **native prompt**
  (оболочка оставляет пустые колонки, приглашение рисует tern по состоянию из
  `TERN_PROMPT_*`; сегменты git/языков/k8s считаются в фоне, на удалённой
  панели — на хосте; пресеты p10k/Starship) и **native completion**
  (кандидатов выбирает оболочка, tern показывает поповер) (факт).
- **Протоколы поверх pty** (факт):
  - **OSC 7501** — статус программы: `ESC ] 7501 ; state=working|waiting|done|failed|clear ST`,
    заведён в terminfo как `Pst`, работает и по SSH;
  - **Tern Surface Protocol** — программа отвечает на `hello` и печатает
    нативный блок среди вывода (радиокнопки, чекбоксы, свои элементы со своим
    CSS, изолированным в блоке), картинки — через `TERN_BLOB_DIR`; описан в
    «Tern SDK book», который за закрытой бетой;
  - **command lenses** — вывод `git`, `ls`, `cargo`, `docker` показывается
    блоками, сырой текст за переключателем;
  - OSC 8 и OSC 52 с политикой Allow/Ask/Never, OSC 9/99/777 — тосты с
    фильтрами, synchronized update; sixel нет; вставка проверяется на опасные
    управляющие коды, переводы строк и объём.
- **Удалённые хосты** (факт): на хосте `tern remote serve` — systemd-сервис
  от root (PAM, setuid, utmp, `KillMode=process`), сессии пользователей
  переживают сервис, как tmux переживает sshd. Вход — ключами из
  `~/.ssh/authorized_keys` с подписью через ssh-agent, правила в
  `access.toml` (`[[allow]]`, `tailscale = true` — вход по личности
  Tailscale). `remote setup HOST` ставит Tern по системному ssh и закрепляет
  ключ хоста; есть `remote doctor`, `remote update` (сессии переживают
  обновление), `remote discover` по tailnet. Локальное эхо с предсказанием
  («echoes at once… before the round trip»); при тишине связи «typing is
  kept», затем переход на новую сеть без ресинка.
- **CLI для скриптов** (факт): `ls`, `inspect`, `new`, `split`, `run`, `send`
  (клавиши, текст, мышь), `capture` (`--html`/`--ansi`/`--scrollback`/`--surfaces`),
  `wait --until prompt|idle`, `events` (JSON-строки), `pip`, `dock`, `move`,
  `whoami` (по `$TERN_WINDOW_KEY`), `open --wait` (годится как `EDITOR`),
  `browser`; у всех `--json`.
- **Клавиши** — `keybinds` в `settings.json`: последовательности как префикс
  tmux, двойное нажатие префикса отдаёт его программе, `"unbind"`; пресеты
  повторяют настоящие умолчания Ghostty, kitty, cmux, tmux; в `settings.json`
  хранится только изменённое (факт).
- **Инструменты разработки** (факт): `tern shot` — офскрин-сценарии, PNG и
  JSON раскладки в обеих темах; безголовый `serve` и `ctl dump|tree|pick|a11y|perf|trace`;
  в сценариях `ready`, `expect <text>`, `alert …` для имитации состояний
  агентов; трейс запуска в Perfetto (`STENCIL_TRACE`); запись mp4;
  воспроизведение записей Surface Protocol.

### Окно чата: Claude Code и другие

Два механизма, и ни один не читает TUI агента с экрана, как наш `chat-view`
(D161).

1. **ACP-чаты** — для Claude Code, Codex, Copilot (крейт `stencil_acp`,
   факт). С настройкой «Open agent commands as ACP chats» набранные в
   оболочке `claude`, `codex`, `copilot` открываются собственным блоком чата;
   `command claude` по-прежнему запускает родной TUI. Адаптеры tern ставит
   сам через npm с точной версией: `@agentclientprotocol/claude-agent-acp@0.88.0`
   (агент — по `CLAUDE_CODE_EXECUTABLE`), `@agentclientprotocol/codex-acp@2.1.1`
   (`CODEX_PATH`), у Copilot ACP встроен (`github-copilot-cli --acp`); свои
   агенты — из реестра agentclientprotocol.com или вручную. Методы в строках:
   `session/new|resume|cancel|close|set_mode|set_model|set_config_option|steering`,
   `terminal/wait_for_exit|release`. Отсюда карточки инструментов и диалог
   разрешений, выбор модели и режима, планы и todo, сабагенты, сообщение
   посреди хода вливается в ход, `@file`, картинки, `/fork`, `/sessions`,
   `/log` с экспортом, вход в отдельном окне, MCP-серверы tern передаются
   агенту. По умолчанию файлы и команды агент делает через tern (`fs/*`,
   `terminal/*`), настройкой — своими инструментами. Минус: нужен Node и
   адаптер, и это не родной Claude Code.
2. **«Нативный вид» omp** — для своего агента omp (Oh My Pi) и Hermes Agent.
   Агент запускается в обычной pty-панели и, увидев tern, шлёт не ячейки, а
   дерево чата на «словаре omp»; tern рисует его своими элементами (стили
   Reader, Console, Spine). Поток идёт через pty — «omp inside tmux… shows
   its native view» (факт), то есть это Surface Protocol или его родственник
   (вывод). Обновления — по поддеревьям с меткой изменения, высоты сообщений
   — в дереве Фенвика (факт, CHANGELOG). Работает по SSH и в tmux, сессия
   переживает перезапуск демона.

**Почему умеет Hermes.** У Hermes Agent (открытый агент на Python) есть
отдельный фронтенд для Tern, который говорит на словаре omp: «Hermes's Tern
frontend draws its chat natively, like omp (it speaks omp's chat
vocabulary)» (факт). Со стороны tern под Hermes только узнавание — иконка,
плитка, подпись; CSS у него общий с omp (`[data-agent='hermes'] >
[data-role^='omp.assistant']`). Кто написал фронтенд, по бинарнику не
определить.

### Android

Факт, если не сказано иное:

- Одна activity `so.stencil.platform.StencilActivity` — наследник
  `NativeActivity` с `lib_name="tern"`; сервисов, receiver'ов, provider'ов
  нет. В `classes.dex` (2 МБ) почти только Kotlin stdlib; своего — мост к
  IME (`EditorView`, `EditorConnection`). В `libtern.so` (135 МБ):
  `android_main`, `android_activity`, `wgpu_hal::vulkan` (`libvulkan.so`,
  `create_android_surface_khr`), запасной `wgpu_hal::gles` через EGL,
  `ANativeWindow_*`, Luau.
- Телефон — полноценный клиент: VT-разбор на телефоне (`osc99`, `osc777` в
  Android-библиотеке — вывод), файлы, git, ноутбуки, SQLite.
- Подключение — QUIC/iroh к `tern remote serve`, спаривание по QR («Connect
  from mobile» / «Scan a pairing code», «with no addresses or keys to
  copy»); нужен UDP 8376 — «tailnet works, SSH tunnels do not».
  `CHANGE_WIFI_MULTICAST_STATE` — вероятно, поиск в LAN (вывод).
- Камера — `libcamera2ndk` и `libmediandk` для QR-сканера на Rust, без ZXing
  и ML Kit.
- IME: `EditorView` держит зеркало `Editable` и реализует
  `setComposingText`, `setComposingRegion`, `finishComposingText`,
  `deleteSurroundingText` — составление текста прямо в терминале: свайп,
  автокоррекция, CJK.
- Кинетическая прокрутка, упругий overscroll, высокая частота экрана через
  `Choreographer` и `ANativeWindow_setFrameRate`.
- Голоса на Android нет (нет `RECORD_AUDIO`); нет foreground service,
  `POST_NOTIFICATIONS`, FCM — в фоне ничего не делает.
- minSdk 28, targetSdk 34, пакет `so.stencil.tern`, `extractNativeLibs=true`
  (на устройстве больше 135 МБ), раздача APK с build.stencil.so.

### Что у tern лучше там, где есть у обоих

1. **Демон переживает обновление и падение** — самый весомый разрыв. У нас
   перезапуск демона сессии переживают (сторожа, D306); выход из системы
   и перезагрузку — нет, [`restore.md`](plan/restore.md) в плане.
2. **Статус агентов — открытым протоколом, а не адаптерами.** OSC 7501 от
   любой программы, шимы для `claude`, `codex`, `copilot`, inbox и баннеры с
   вопросом агента, статус на значке каждой панели. У нас хуки и закрытый
   список из двух адаптеров. Сделано у нас 2026-10-20 (D297): OSC 7501
   оказался общим — его говорят и Claude Code, и Codex; хуки удалены.
3. **Scrollback**: 200 000 строк со сжатием страницами и лимитом на диске
   против наших 10 000; идея та же, у них щедрее при ограниченной памяти.
4. **Shell integration**: terminfo на хосты через подменённый `ssh`, флаги
   отключения по группам, защита от алиасов; у нас OSC 7 и 133.
5. **Удалённые хосты**: QUIC/iroh без VPN, сервис переживает разрыв, локальное
   эхо, роуминг, `doctor`, установка одной командой. Наша схема через ssh
   проще, их — держит мобильную связь. Дёшево перенять `doctor` и
   предиктивное эхо.
6. **Телефон**: один код интерфейса на всех платформах (цена — APK 61 МБ и
   свой фреймворк); IME с составлением текста в терминале — у нас `TYPE_NULL`
   и отдельная строка (MB6); это самое ценное, что переносится без смены
   стека; связь через iroh без проброса портов.
7. **Клавиши**: последовательности, `"unbind"`, пресеты чужих терминалов,
   в файле только изменённое.
8. **Шрифты**: UI- и Code-шрифт отдельно, размер UI отдельно от терминала,
   `adjust_cell_height`.
9. **Безопасность**: политика OSC 52 и OSC 8, проверка вставки, Secure
   Keyboard Entry на macOS.
10. **Проверки**: машиночитаемое дерево элементов и эталонные скриншоты;
    по смыслу это наши слои тестов, но с более удобным инструментом.

**Где molf лучше:** голос на телефоне (MB12) и уведомления на нём (MB9),
локализация, размер, минимализм.

### Чего у molf нет

Ближе к нашим принципам — кандидаты в план:

- CLI для скриптов с `--json` и `wait --until prompt|idle` — первый шаг
  `cli-and-plugins.md`, не требует решать форму плагинов.
- OSC 7501 — статус от любой программы; сверить с OSC 9;4 и OSC 777/99.
- Уведомления программ через OSC 9/99/777 с фильтрами.
- kitty graphics и kitty keyboard — проверить, что из этого уже даёт
  libghostty-vt.
- ACP как путь к чату с Claude Code вместо разбора TUI.
- Плагины на Luau в демоне: `plugin.toml`, `tern plugin install
  github.com/…`, `link`, `types` (генерирует `tern.d.luau` для luau-lsp);
  API `tern.on("agent_finished")`, `tern.fetch`, `tern.secrets` (keychain),
  `cx.layout:split|park|arrange|snapshot`, `cx.session:read|panes|surface`,
  `cx.agents:list|start|ask`, `cx.db`, `cx.canvas`, `cx:pick`/`cx:prompt`;
  плагин делится на `host.luau` (демон) и `window.luau` (окно), добавляет
  типы блоков, команды палитры, клавиши, CSS, сегменты статус-строки;
  песочницы нет — «Installing a plugin means trusting it»; есть Go SDK.
  Согласуется с нашим допущением «плагин — клиент протокола», только у tern
  интерпретатор встроен в демон.

Расширение продукта — по нашим правилам ответ по умолчанию «нет»:

- Surface Protocol и command lenses; native prompt и поповер дополнения.
- Свой агент omp, ассистентка Carly (читает панели, печатает, перестраивает
  сплиты, цепочки агентов, задачи по расписанию, realtime-голос).
- Блоки помимо терминала: браузер (webkit2gtk, `tern browser` для
  автоматизации), редактор (code, markdown WYSIWYG, hex, diff, медиа,
  3D STL/VRML), ноутбуки, SQLite, git, холст с пером, доска, Files.
- Раскладки `pip`, `dock`, `park`, режимы rail/float/tiles/studio, peek.
- Веб-клиент; глобальная горячая клавиша, автообновление по дельте, эффекты
  курсора (шейдеры Ghostty и Neovide), питомец Clawdi.

### Файлы в удалённую сессию (разбор 2026-10-22, к D315)

- Десктоп (факт, CHANGELOG 0.8.2 и 0.8.4): картинка из буфера и
  перетащенные или вставленные файлы в панели удалённого хоста едут на
  хост, в терминал вставляется путь; «Tern saves the image on the host and
  pastes its path». Каталог — `~/.cache/tern/attachments`; запись через
  `.<имя>.part-<id>`; методы `put`, `paste_prepare`, поля `uploadCredit`,
  `chunks`, `onResumeUpload` — куски с окном и докачкой (вывод). Папки —
  «Folders can't be attached». Подменных `xclip`/`wl-paste` на хосте в
  бинаре нет: ловится только своя клавиша вставки (вывод).
- Тот же компьютер: вставка скопированных файлов печатает пути в кавычках
  (0.6.3), перетаскивание — тоже, с «рябью» в месте падения.
- Телефон (факт, манифест и `classes.dex` APK): одна `MAIN`-активность,
  `SEND`, выбора файла и `commitContent` нет; из буфера только
  `coerceToText`. Отправить картинку с телефона в tern нельзя.

Повторить: `strings` как выше, затем `grep -n 'attachments\|paste_prepare\|uploadCredit'`
и `grep -nE '^- .*(pasted|dragged)'` по `lin.txt`; `unzip` APK и
`strings -el AndroidManifest.xml`.

### Стоит ли брать их стандарты

- **OSC 7501 — да.** Одна последовательность, без зависимостей, открывает
  статус любой программе. Это не стандарт, а решение одной компании в бете,
  поэтому — как один из входов наряду с OSC 9;4 и OSC 777/99.
- **Surface Protocol / словарь omp — нет.** Спецификация за закрытой бетой,
  без версий и обещаний совместимости; реализация требует DOM-подобного
  движка с самописным подмножеством CSS внутри панели — по сути повторить
  Stencil поверх GPUI; понимают его omp и Hermes, Claude Code и Codex — нет.
- **ACP — да, для чата.** Открытая спецификация и реестр, Zed живёт на нём
  в продакшене, адаптеры для Claude Code и Codex поддерживают их авторы.

Это оценка, не решение: решения нет, пока владелец не скажет и запись не
появится в [`decisions.md`](decisions.md).

---

## Чего здесь нет и почему

- **wry / tauri** — вопрос webview пока не стоит.
- **wezterm, tmux, zellij** — общий мультиплексорный опыт покрыт herdr.
