# Семь архитектур, которых не было на столе

Прочитано целиком: `brief.md`, `tasks.md`, `evaluation.md`, `solutions-free.md`,
разделы `prior-art-complex.md` про Zellij, Zed, Orca, herdr, Nushell, Raycast,
Obsidian, Tauri, Emacs, tmux. Из проекта прочитано: `CLAUDE.md`,
`docs/spec/plugins.md` (начало, PL1, PL22), `docs/spec/protocol.md` (PR1–PR13),
`docs/spec/daemon.md` (DM8–DM22), `docs/vision.md` («Граница ядра и плагина»),
`docs/decisions.md` (D43, D44). Ничего не менялось.

Задача была: придумать варианты, отличающиеся **точкой зрения**, а не деталями.
Ниже семь. Пять из них ломают что-то закреплённое, и я это называю в каждом
разделе явно — решать это владельцу, не мне.

---

## 0. Сдвиг, который объединяет все семь

Все шесть кандидатов из `evaluation.md` (три модели, A, B, гибрид H) спорят о
двух вещах: **кто кого зовёт** и **как гость ждёт**. Но у всех шести есть общая
посылка, которую не взвешивал никто, включая свободный отчёт:

> **плагин — это код внутри нашего процесса.**

Из неё растёт весь список `H1…H14, P1, P2` — четырнадцать возможностей хоста,
без которых ни один кандидат не проходит задачи. Посмотри на этот список
глазами человека, который не знает слова «wasm»:

| нужно хосту | что это, если плагин — обычная программа |
|---|---|
| H1 `download` с распаковкой, sha256, прогрессом | `curl`, `requests`, `reqwest` |
| H2 `platform.current`, `which` | `uname`, `shutil.which` |
| H3 таймер `wake-after` | `sleep` |
| H4 `fs-watch` с дебаунсом | `notify`, `watchdog` |
| H5 долгий процесс, потоки, группы, `kill(sig)`, обрамление | `subprocess.Popen` |
| H9 allowlist доменов | не нужен: нет песочницы, нечего разрешать |
| H10 узел-лог с кольцом | нужен всё равно (это UI) |
| P1 именованные трубы с backoff и linger | `dict` и `try/except` |
| P2 пачкование кадров | не нужно: кадр не пересекает границу инстанции |

**Десять из четырнадцати возможностей хоста существуют только потому, что
плагин не имеет права быть программой.** Гибрид H — самый честный способ вернуть
плагину права программы, не разрешая ему быть программой; он поэтому и самый
дорогой по коду хоста («наибольший объём из всех шести» — его собственная
оценка).

И то же самое с четырьмя желаниями владельца. Они выглядят как четыре разные
претензии, а это четыре симптома одной причины:

| желание владельца | почему оно не выполняется |
|---|---|
| 1. «гибко: сокеты, любые либы» | программе это дано; не-программе — нет |
| 2. «сотни килобайт не важны» | не проблема ни в одном варианте |
| 3. «скачать бинарник и запустить» | программе это две строки |
| 4. «плагин не мёртв между вызовами, event loop» | у программы он и есть, это `main` |

Семь вариантов ниже — семь разных ответов на вопрос «а что, если снять именно
эту посылку», плюс два (К1, К7), которые снимают не её, а другую: «панель — это
дерево узлов» и «плагин пишет человек».

Оговорка, которую надо сказать сразу: **D43 принят 2026-09-13, то есть в день
этого разбора**, и он прямо закрывает уровень C (плагин — нативная программа).
Четыре из семи вариантов ниже — это пересмотр D43. По правилам `CLAUDE.md`
пересмотр идёт к владельцу, а не в код. При этом сам D43 честно записал, на чём
он держится, и одна из его посылок — «плагин-процесс, говорящий нашим
контрактом, не собран никогда, ни у нас, ни в спайке». Это не доказательство
невозможности, это описание пробела.

---

# К1. «Плагин пишет агент»: API как цель генерации

## Суть

1. Целевой пользователь molf работает с Claude Code. Самый частый плагин — не
   опубликованное расширение, а одноразовая панель по одной фразе: «покажи мне
   логи docker», «панель моих PR», «очередь задач агентам».
2. Значит, API оценивается не по красоте, а по одному числу: **доля плагинов,
   которые LLM пишет правильно с первой попытки**.
3. Из этого следуют пять требований, и они жёстче любых архитектурных.
4. **Нет шага сборки.** Плагин на Rust под `wasm32-wasip2` — это `cargo`, целевая
   платформа, совпадение версий `wit-bindgen`, и 30–90 с на итерацию. За час
   агент успеет пять–десять итераций, и половина уйдёт на borrow checker и
   `async`, то есть на вещи, к задаче не относящиеся.
5. **Ни одного невидимого правила.** Все смертельные ловушки из `evaluation.md`
   — «дроп хендла = отмена», «не `await` в UI-роли», «не `borrow_mut` через
   await» — это правила, которых не видно в форме кода. LLM нарушает такие
   правила уверенно и молча.
6. **Нет жизненного цикла в голове.** Идеал: `состояние → вид` чистая функция,
   `действие → эффекты` чистая функция, всё остальное — хоста.
7. **Проверка без окна.** `molf plugin render fixture.json` печатает панель
   текстом. Агент крутит цикл «правка → снимок → сравнение» сам, без человека.
   Это самый дешёвый рычаг во всём документе, и он бесплатен, если вид — чистая
   функция.
8. **Ошибка при загрузке, с местом.** Схема проверяется до запуска, ошибка
   показывается в самой панели со строкой и колонкой.
9. Форма, которая из этого получается: плагин — **один файл-декларация**:
   источники (команда/файл/HTTP/события сессий), состояние (документ), панель
   (архетипы, не дерево), действия (список эффектов).
10. Логика, которую декларация не выражает, пишется **обычной программой на
    языке, который модель уже знает**, и подключается как источник.

## Код автора: задача 5 (docker), чистая декларация

```toml
# ~/.config/molf/plugins/docker/plugin.toml — весь плагин. Один файл, без сборки.
id = "docker"; name = "Docker"; api = 1

# ---- источники: что молф запускает и как разбирает --------------------------
[source.ps]
cmd    = ["docker", "ps", "-a", "--format", "json"]
env    = { DOCKER_HOST = "{settings.docker_host}" }  # поменялась настройка —
format = "ndjson"                                    # хост сам пересоздал источник
every  = "2s"                # только пока панель видима: гейт — правило хоста
key    = "ID"                # ключ строки; по нему хост диффит таблицу

[source.events]
cmd     = ["docker", "events", "--format", "json"]
env     = { DOCKER_HOST = "{settings.docker_host}" }
format  = "ndjson"
mode    = "stream"           # долгий процесс; упал — перезапуск хостом
restart = { base = "1s", max = "10m" }
invalidates = ["ps"]         # пришло событие — перечитать ps немедленно

[source.logs]
cmd    = ["docker", "logs", "-f", "--tail", "5000", "{row.ID}"]
format = "lines"
mode   = "stream"
per    = "row"               # по потоку на раскрытую строку; свернули — погас

[source.stats]
cmd    = ["docker", "stats", "--no-trunc", "--format", "json", "{picked.ID}"]
format = "ndjson"
mode   = "stream"
per    = "view"              # выбор контейнеров для метрик у каждого окна свой

# ---- панель: архетипы, а не дерево узлов ------------------------------------
[panel]
title-key = "docker-panel"
tabs = ["containers", "logs", "metrics"]

[panel.containers]
kind = "table"
rows = "ps"
columns = [
  { title-key = "col-name",  path = "Names" },
  { title-key = "col-state", path = "State", as = "state" },
  { title-key = "col-image", path = "Image" },
  { title-key = "col-up",    path = "CreatedAt", as = "relative-time" },
]

[panel.logs]
kind  = "log"                # кольцо, поиск, пауза, follow, счётчик потерь — хоста
lines = "logs"

[panel.metrics]
kind   = "chart"
window = "5m"
series = [{ from = "stats", path = "CPUPerc", label-key = "cpu" },
          { from = "stats", path = "MemPerc", label-key = "mem" }]

# ---- действия ---------------------------------------------------------------
[[action]]
id = "start"; on = "row"; title-key = "docker-start"
run = ["docker", "start", "{row.ID}"]

[[action]]
id = "remove"; on = "row"; title-key = "docker-remove"; confirm = true
run = ["docker", "rm", "-f", "{row.ID}"]

[[action]]
id = "shell"; on = "row"; title-key = "docker-shell"; key = "cmd-enter"
session = { cmd = ["docker","exec","-it","{row.ID}","sh"], reveal = true }

[[action]]
id = "up"; on = "panel"; title-key = "compose-up"
run = ["docker", "compose", "up", "-d"]; cwd = "{project.compose_dir}"
```

Пятьдесят пять строк, шесть требований задачи 5 из семи, ноль строк кода. Это
ровно тот объём, который LLM пишет верно с первого раза, потому что каждая
строка самодостаточна и проверяема схемой.

## Код автора: задача 3 (swarm) — и место, где декларация ломается

```toml
id = "swarm"; name = "Swarm"; api = 1

[state]                        # документ плагина; хост хранит, версионирует, отдаёт
file = "queue.json"            # переживает перезагрузку плагина и рестарт демона

[source.queue]                 # логику очереди декларация не выражает — помощник
cmd    = ["python3", "{plugin_dir}/swarm.py", "run"]
format = "ndjson"
mode   = "stream"
restart = { base = "1s", max = "30s" }

[panel]
kind = "list"
rows = "queue"
row  = { key = "id", title = "title", subtitle = "state",
         badges = ["agent", "branch"],
         detail = { kind = "log", lines = "tail" } }   # последние 20 строк

[[action]]
id = "add"; on = "panel"; title-key = "swarm-add"
form = [ { id = "title",  kind = "text" },
         { id = "prompt", kind = "textarea" },
         { id = "branch", kind = "text" },
         { id = "agent",  kind = "select", options = ["claude","codex","aider"] },
         { id = "new_worktree", kind = "switch", default = true } ]
run  = ["python3", "{plugin_dir}/swarm.py", "add", "--json", "{form}"]

[[action]]
id = "stop"; on = "row"; run = ["python3","{plugin_dir}/swarm.py","stop","{row.id}"]
[[action]]
id = "accept"; on = "row"; confirm = true
run = ["python3","{plugin_dir}/swarm.py","accept","{row.id}"]
[[action]]
id = "reveal"; on = "row"; reveal = { session = "{row.session}" }
```

```python
# swarm.py — вся логика очереди. Молф её не видит и видеть не хочет.
# Обрати внимание: помощнику нужны сессии молфа, а сессии — единственное, чего
# нет в мире «запусти команду». Он берёт их через CLI молфа (DM22).
def run():
    q = load()
    while True:
        reconcile(q)                       # нашлись ли свои сессии после рестарта
        while running(q) < cfg("max_parallel", 3):
            t = next_pending(q)
            if not t: break
            if t["new_worktree"]:
                sh(["git","worktree","add","-b",t["branch"],dirof(t)])
            t["session"] = sh_json(["molf","spawn","--json","--cwd",dirof(t),
                                    "--tag", f"swarm:{t['id']}",
                                    "--", *agent_cmd(t["agent"])])["session"]
            sh(["molf","send",t["session"],"--submit",t["prompt"]])
            t["state"] = "running"
        for ev in poll_agent_events():     # molf watch-agents --tag swarm --json
            on_agent(q, ev)
        for t in q["tasks"]:
            t["tail"] = sh(["molf","tail",t["session"],"-n","20"]).splitlines()
        emit_ndjson(q["tasks"])            # ← кадр панели
        save(q); time.sleep(0.5)
```

Вот здесь и видно границу. Задача 5 легла в декларацию целиком. Задача 3 не
легла: `max_parallel`, «застрял 10 минут», «Ctrl-C, через 5 с убей» — это
машина состояний, а декларативная машина состояний это язык, и язык придётся
изобретать. Я попробовал (правила `when/then`, сверка `keep = {count, of, do}`)
и отбросил: **у собственного DSL ноль примеров в обучении модели**, а у Python
их миллионы. Собственный язык ради «чтобы LLM писал лучше» даёт обратный эффект.

Итог задачи 3 в К1: выполняется, но декларация в ней — только проводка, а
содержание в помощнике. И помощнику нужен доступ к сессиям, то есть к молфу. Он
берёт его через `molf` CLI, а CLI по DM22 говорит с демоном тем же протоколом,
что окно. **Это уже вариант К4, просто вид сбоку.**

## Что видит пользователь

- **Зависание.** Источник — процесс с таймаутом хоста. Повис `docker ps` —
  строка таблицы гаснет и показывает «источник не ответил, 5 с», остальные
  вкладки живут. Панель не зависает никогда, потому что панели нечем зависнуть.
- **Падение.** `exit 1` источника → в панели красная полоса с последними
  строками stderr и кнопкой «повторить». Пользователь видит настоящую причину,
  а не «плагин упал».
- **Обновление.** Переписал файл — хост перечитал схему и перерисовал. Доли
  секунды, состояние (документ) не теряется. Лучший вариант из семи.
- **Три окна.** Проблемы нет: плагин не держит состояния представлений вовсе.
  Источник с `per = "view"` заводится на окно, остальные — общие, хост дедуплицирует
  по (команда, cwd, env).

## Что невозможно

Долгий протокольный клиент (LSP по stdio с состоянием между кадрами); любая
логика сложнее «отфильтруй и покажи» без помощника; точное управление
раскладкой; всё, чего нет в словаре источников и архетипов.

## Чем платим

Изобретаем схему и валидатор. Появляется второй вид артефакта (декларация)
рядом с wasm, то есть D43 под вопросом. И главное — **платим тем, что половина
реальных плагинов оказывается «декларация + помощник», а помощник неизбежно
хочет говорить с молфом**, то есть К1 сам по себе не замкнут.

## Против гибрида H

- **Проще:** нет ни одного из четырнадцати импортов хоста в контракте автора;
  автор ничего не «ждёт»; тест без окна; редактирование без сборки.
- **Хуже:** потолок выразительности низкий (ниже даже B), собственный язык,
  а для нетривиального плагина всё равно нужен второй механизм.

## Меняет ли это выбор механизма

Да, и в неожиданную сторону. Не «wasm или не wasm», а **«сборка или не сборка»**.
Если плагин, написанный агентом за час, должен собираться `cargo`, то основной
сценарий владельца не работает по причине, к архитектуре отношения не имеющей.
Из этого есть выход, не ломающий D4/D43, — см. К5, где JS компилируется в
wasm-компонент готовым инструментом, а не нами.

---

# К2. «Плагин = MCP-сервер»

## Суть

1. Плагин молфа — обычный MCP-сервер. Молф — его MCP-клиент.
2. `tools/list` → команды молфа. JSON Schema инструмента — это уже описание
   формы: поля, типы, обязательность. Форму рисует хост.
3. `resources` → панели. Ресурс с mime-типом `application/vnd.molf.ui+json`
   возвращает снимок панели; `resources/subscribe` +
   `notifications/resources/updated` → перерисовка. Это **тянущий рендер**,
   который `evaluation.md` рекомендует в §11.6, и он тут даром.
4. `notifications/progress` с `progressToken` → прогресс скачивания.
5. `logging/message` → журнал плагина.
6. `roots` (клиент сообщает серверу каталоги в работе и уведомляет об их смене) →
   контекст проекта и worktree. Совпадение почти дословное.
7. `elicitation/create` (сервер просит у клиента ввод по схеме) → диалог у
   пользователя, инициированный плагином. `sampling/createMessage` → плагин
   может спросить **модель пользователя**: «суммируй этот диф».
8. Тот же самый артефакт обслуживает и человека, и агента: инструмент, который
   человек жмёт кнопкой, агент зовёт из сессии. Ни один из шести кандидатов
   такого не даёт.
9. Экосистема существует: у целевого пользователя уже настроено несколько
   MCP-серверов. День первый — все они видны в палитре команд, ноль строк кода.
10. LLM пишет MCP-сервер лучше, чем что-либо другое в этом документе: SDK на
    всех языках, тысячи примеров в обучении.

## Код автора: задача 3 (swarm)

```ts
// swarm/index.ts — обычный MCP-сервер на TypeScript. Пишется за двадцать минут.
import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { StdioServerTransport } from "@modelcontextprotocol/sdk/server/stdio.js";
import { z } from "zod";
import { molf } from "./molf.js";   // второй канал: протокол молфа, см. «ломается»

const UI = "application/vnd.molf.ui+json";
const s = new McpServer({ name: "swarm", version: "1.0.0" });
const q = loadQueue();              // очередь на диске, переживает всё

// Инструмент = и команда молфа, и инструмент агента. Один и тот же.
s.registerTool("swarm_add",
  { title: "Add task",
    inputSchema: { title: z.string(), prompt: z.string(), branch: z.string(),
                   agent: z.enum(["claude", "codex", "aider"]),
                   newWorktree: z.boolean().default(true) } },
  async (a) => { q.push({ ...a, id: q.nextId(), state: "pending" });
                 save(q); await pump(); touch();
                 return { content: [{ type: "text", text: `queued ${a.title}` }] }; });

s.registerTool("swarm_stop", { inputSchema: { id: z.number() } }, async ({ id }) => {
  const t = q.get(id);
  await molf.sessionSignal(t.session, "INT");
  setTimeout(async () => { await molf.sessionClose(t.session);   // worktree оставляем
                           t.state = "cancelled"; save(q); touch(); }, 5000);
  return { content: [{ type: "text", text: "stopping" }] };
});

s.registerTool("swarm_accept", { inputSchema: { id: z.number() } }, async ({ id }) => {
  const t = q.get(id);
  await exec(`git -C ${mainWorktree()} merge ${t.branch}`);
  t.state = "merged"; save(q); touch(); return ok();
});

// Ресурс = панель. Молф читает его и рисует нативно; уведомление = перерисовка.
s.registerResource("queue", "molf://panel/queue", { mimeType: UI }, async (uri) => ({
  contents: [{ uri: uri.href, mimeType: UI, text: JSON.stringify({
    kind: "list",
    rows: q.tasks.map(t => ({
      key: String(t.id), title: t.title, subtitleKey: `swarm-state-${t.state}`,
      badges: [t.agent, t.branch],
      detail: { kind: "log", lines: t.tail },        // последние 20 строк
      actions: t.state === "running" ? ["swarm_stop"] : ["swarm_start"],
    })),
    panelActions: ["swarm_add", "swarm_report"],
  }) }],
}));

const touch = () => s.server.sendResourceUpdated({ uri: "molf://panel/queue" });

// Всё «долгое» — обычные библиотеки. Ни одного импорта хоста, ни одного ожидания
// в чужой терминологии: это просто async-функция в Node.
async function pump() {
  while (q.running() < cfg.maxParallel) {
    const t = q.nextPending(); if (!t) return;
    if (t.newWorktree) await exec(`git worktree add -b ${t.branch} ${dir(t)}`);
    t.session = await molf.sessionCreate({ cwd: dir(t), cmd: agentCmd(t.agent),
                                           tags: { swarm: String(t.id) } });
    await molf.sessionSend(t.session, t.prompt, { submit: true });
    molf.onAgent(t.session, st => {
      if (st === "waiting") stuckTimer(t);
      if (st === "done") finish(t);                  // git diff --stat в карточку
      touch();
    });
    t.state = "running"; save(q); touch();
  }
}
await s.connect(new StdioServerTransport());
```

## Код автора: задача 5 (docker)

Ноль строк: у пользователя уже стоит docker-MCP-сервер, и его инструменты
появляются в палитре в день первый. Панель добавляется двадцатью строками:

```ts
s.registerResource("containers", "molf://panel/containers", { mimeType: UI },
  async () => ({ contents: [{ uri: "molf://panel/containers", mimeType: UI,
    text: JSON.stringify({
      kind: "table",
      columns: [{ key: "name" }, { key: "state", as: "state" }, { key: "image" }],
      rows: (await docker.ps()).map(c => ({ key: c.Id, cells: [c.Names, c.State, c.Image],
                                            actions: ["start", "stop", "shell"] })),
    }) }] }));

// поток /events держим сами, обычной библиотекой, и дёргаем уведомление
docker.events().on("data", () => s.server.sendResourceUpdated(
  { uri: "molf://panel/containers" }));

// живые логи — тоже ресурс, но «дописываемый»: молф держит кольцо, мы шлём хвост
docker.logs(id).on("line", l => s.server.notification({
  method: "notifications/molf/append", params: { uri: `molf://log/${id}`, line: l } }));
```

## Что видит пользователь

- **Зависание.** MCP-сервер — процесс. Не ответил на `resources/read` за N мс →
  панель тускнеет, «плагин не отвечает, N с», кнопка «перезапустить». Соседи не
  задеты никогда: у них свои процессы.
- **Падение.** Процесс умер → молф перезапускает с backoff, панель показывает
  код выхода и хвост stderr. Инструменты в палитре помечены «недоступен».
- **Обновление.** Перезапуск сервера; подписки на ресурсы восстанавливаются
  автоматически; **дети сервера (rust-analyzer) умирают вместе с ним**, если
  автор не позаботился, — та же дыра, что у свободного варианта A.
- **Три окна.** Здесь MCP жмёт: `roots` — свойство соединения, а не панели.
  Либо соединение на контекст (три окна = три процесса, как инстанс-на-клиента у
  Zellij, и тогда общей очереди нет), либо представление уезжает в URI
  (`molf://panel/queue?view=7`), и тогда одно соединение обслуживает всех, но
  `roots` приходится дублировать в параметрах каждого чтения.

## Где ломается

1. **MCP однонаправлен.** Сервер может обратиться к клиенту ровно тремя
   способами: `sampling`, `elicitation`, `roots/list`. «Плагин командует хостом»
   — создать сессию, вставить текст, показать вкладку — в MCP **не выражается**.
   В коде выше это видно по объекту `molf.*`: ему нужен второй канал, и этот
   канал — протокол молфа. То есть К2 не самодостаточен и сводится к К4 плюс
   MCP-обёртка сверху.
2. **UI в MCP нет.** Мы изобретаем `molf://` и свой mime-тип. Получается
   собственный контракт в одежде стандарта.
3. **Песочницы нет** (если только сервер не запущен как wasm — см. ниже).
4. **Потока байт нет.** Логи — это уведомления, то есть наше расширение.
   Обратного давления в протоколе нет, потолок наш.
5. **Мы не владеем стандартом.** MCP меняется примерно раз в квартал; мы
   следуем.

## Что невозможно

Жёсткие лимиты памяти/CPU без ОС-механизмов; «один файл, который видно, не
запуская»; гарантия, что плагин не читает `~/.ssh`.

## Чем платим

Зависимость от чужой спецификации; свой UI-слой поверх неё; второй канал для
команд хосту. И установка плагина становится установкой пакета npm/pip, то есть
тянет чужой рантайм — прямой удар по «один бинарник, без Electron».

## Против гибрида H

- **Проще:** контракт уже написан и не нами; автор пишет то, что модель умеет
  писать лучше всего; тянущий рендер и прогресс — даром; один артефакт служит
  человеку и агенту.
- **Хуже:** однонаправленность (нужен второй канал), нет песочницы, нет UI в
  стандарте, зависимость от чужих релизов.

**Что из К2 стоит взять при любом исходе.** Идея «плагин служит и человеку, и
агенту» стоит отдельно от механизма: молф всё равно должен быть MCP-**сервером**
для агентов в сессиях (сессии, проекты, git, worktree как инструменты). Это
делается один раз поверх уже существующего протокола и не зависит ни от чего в
этом документе.

---

# К3. «Плагин = сессия»

## Суть

1. У демона уже есть сессия: процесс, живущий сам по себе, переживающий закрытие
   окна и переподключение клиента, видимый из нескольких окон, убиваемый,
   перезапускаемый, со своим `cwd`, окружением, именем и метками (DM8–DM14).
2. Плагин — **сессия с `kind = "panel"`**: тот же запуск, но не PTY, а пара труб,
   и на stdout не ANSI, а кадры (NDJSON или msgpack).
3. Всё, что демон уже умеет для сессий, работает даром: список, attach из
   нескольких окон, `generation`, дельты, kill, метки, поиск по меткам,
   восстановление после рестарта демона (DM13).
4. Надзор — операционной системы. Зависший плагин убивается `SIGKILL`; память
   ограничивается `rlimit`/cgroup; процессор виден в списке.
5. Плагин запускает свои процессы сам. `git worktree add`, `rust-analyzer`,
   `docker logs -f` — это `subprocess`, а не импорт хоста.
6. Обратная совместимость в другую сторону: **`kind = "tui"` — панель, в которой
   PTY-сессия**, отрисованная нашим же движком терминала. Плагин, который ещё не
   умеет кадры, работает как TUI-программа. Это herdr дословно
   (`src/app/api/plugins/panes.rs`).
7. Следствие пункта 6 — самое сильное прикладное следствие во всём документе:
   **любая TUI-программа становится панелью молфа сегодня**. `lazydocker`,
   `gh dash`, `k9s`, `lazygit` — задачи 2, 4 и 5 имеют готовые решения, которым
   по пять лет.
8. Молф рисует нативно то, что достойно нативного; остальное живёт как TUI и
   может «дорасти» до кадров без смены механизма.
9. Плагин виден человеку как процесс: `molf list` показывает его рядом с
   сессиями, stderr — журнал, «убить» — та же клавиша, что у шелла.
10. Ломает D4, D5, D43 (не wasm, не Rust, не один механизм) — и ничего больше.

## Код автора: задача 3 (swarm)

```rust
// swarm — обычная программа. Молф запускает её как сессию kind = "panel":
// stdin — события построчно, stdout — кадры. Ни SDK, ни wasm, ни чужой цели сборки.
fn main() -> io::Result<()> {
    let mut q = Queue::load("queue.json")?;          // очередь переживает всё
    let out = io::stdout();
    let mut views: HashSet<ViewId> = HashSet::new();

    for line in io::stdin().lock().lines() {
        match serde_json::from_str::<Event>(&line?)? {
            // Первое письмо: кто мы, какие окна смотрят, какой проект.
            Event::Hello { project, .. } => {
                q.reconcile(&call(&out, Cmd::SessionList { tag: "swarm" })?)?;
                call(&out, Cmd::Watch { path: project.join("tasks.yaml") })?;
            }
            Event::ViewOpened { view, .. } => { views.insert(view); }
            Event::ViewClosed { view }     => { views.remove(&view); }  // очередь живёт
            Event::Changed { .. }          => q.import_yaml()?,          // свой крейт
            Event::Agent { session, state } => q.on_agent(session, state),
            Event::Action { view, id, fields } => match id.as_str() {
                "add"    => q.push(Task::from_form(&fields)),
                "stop"   => {
                    let t = q.get(fields.u64("task"));
                    call(&out, Cmd::SessionSignal { session: t.session, sig: Sig::Int })?;
                    q.kill_after(t.id, Duration::from_secs(5));   // обычный дедлайн
                }
                "answer" => call(&out, Cmd::SessionSend { session: q.session_of(&fields),
                                    text: fields.str("reply"), submit: true })?,
                "accept" => { Command::new("git")
                                .args(["merge", &q.get(fields.u64("task")).branch])
                                .current_dir(q.main_worktree()).status()?; }
                "reject" => { Command::new("git")
                                .args(["worktree","remove","--force", &q.dir_of(&fields)])
                                .status()?; }
                "reveal" => call(&out, Cmd::Reveal { view, session: q.session_of(&fields) })?,
                "report" => fs::write(q.project().join("swarm-report.md"), q.markdown())?,
                _ => {}
            },
            Event::Tick => {}      // молф будит раз в 200 мс, пока панель видима
        }
        q.pump(&out)?;             // max_parallel, worktree, запуск сессий
        q.expire()?;               // «застрял 10 минут», «убить через 5 секунд»
        q.save()?;
        for v in &views { publish(&out, *v, q.render(*v))?; }
    }
    Ok(())
}

// Запуск задачи — три шага подряд, потому что это обычная программа.
fn start(out: &impl Write, t: &mut Task) -> io::Result<()> {
    if t.new_worktree {
        Command::new("git")
            .args(["worktree", "add", "-b", &t.branch, &t.dir()]).status()?;
    }
    // Сессии — единственное, что принадлежит молфу. Всё остальное — наше.
    let s = call(out, Cmd::SessionCreate { cwd: t.dir(), cmd: agent_cmd(&t.agent),
                                           tags: [("swarm", t.id.to_string())] })?;
    call(out, Cmd::SessionSend { session: s, text: t.prompt.clone(), submit: true })?;
    call(out, Cmd::SessionTail { session: s, lines: 20 })?;  // хвост экрана письмами
    t.state = State::Running { session: s, since: Instant::now() };
    Ok(())
}
```

## Код автора: задача 5 (docker)

```toml
id = "docker"; name = "Docker"; api = 1

[panel]
kind = "tui"                 # панель — PTY-сессия; рисует наш же движок терминала
cmd  = ["lazydocker"]
cwd  = "{project.root}"
env  = { DOCKER_HOST = "{settings.docker_host}" }   # сменилась — перезапуск

[[command]]
id = "docker-shell"; key = "cmd-shift-d"; title-key = "docker-shell"
session = { cmd = ["docker","exec","-it","{pick:container}","sh"], reveal = true }
```

Двенадцать строк. Из семи требований задачи 5 `lazydocker` выполняет шесть:
список с состоянием, живое обновление, start/stop/restart/remove, `exec` шеллом,
потоковые логи с поиском, метрики (у него ASCII-графики). Не выполняет одно:
«выбор контейнеров для метрик — per-view», потому что TUI один на всех.

Это — цена и выгода одним куском: **шестьдесят человеко-часов чужой работы за
двенадцать строк, с потерей нативности и per-view состояния.** Хочешь нативно —
пиши кадры, как в задаче 3.

## Что видит пользователь

- **Зависание.** Кадры перестали приходить → панель тускнеет, сверху полоса
  «не отвечает, 4 с», кнопка «убить». Соседние панели — другие процессы, их это
  не касается вообще. Жёсткий случай (`D`-state на повисшем NFS) утечёт в ОС, а
  не в демон: демон просто забывает про процесс. **Строго лучше wasm**, где
  зависший в хостовом вызове гость утаскивает поток и память стора внутрь
  демона (дыра S3 из `evaluation.md`, одинаковая у всех шести кандидатов).
- **Падение.** Код выхода и последние строки stderr прямо в панели; перезапуск
  с backoff по политике манифеста; три падения подряд — кнопка вместо
  автозапуска. Пользователь впервые видит настоящую причину.
- **Обновление.** Как перезапуск сессии: секунда, последний кадр остаётся на
  экране, чтобы не мигало. Дети плагина умирают вместе с ним — если это дорого
  (LSP), плагин заводит их как **сессии молфа с меткой** и после рестарта
  находит по метке; тогда переживают и рестарт демона.
- **Три окна.** Даром: это ровно `Attach` из PR11, и он уже спроектирован и
  измерен.

## Что невозможно

Песочница (плагин = права пользователя). Артефакт «один файл» (скрипт тянет
интерпретатор; бинарник — платформо-зависим). Жёсткий потолок памяти на macOS
без cgroups (`rlimit` слабее; не проверял). Проверка ключей каталога i18n
компилятором — ключи станут строками на проводе, а гейт каталога превратится в
линт при установке.

## Чем платим

D4, D5, D43. Установка плагина становится установкой программы, со всем, что
из этого следует: платформы, зависимости, доверие. Появляется новая роль в
списке сессий, которую надо объяснить человеку.

## Против гибрида H

- **Проще:** исчезают H1, H2, H3, H4, H5, H9, P1, P2 — восемь из четырнадцати
  возможностей хоста, включая всю подсистему именованных труб с политиками
  живучести, ради которой H и был собран. Надзор — ОС, а не наш. Живой вывод
  для TUI-панели рисует наш терминальный движок, который уже написан.
- **Хуже:** нет песочницы; нет типизации на границе (JSON против Canonical ABI);
  потолок памяти зависит от ОС; «посмотреть плагин, не запуская» невозможно.

---

# К4. «Плагин = клиент демона»

## Суть

1. У молфа **уже есть** версионированный протокол с согласованием возможностей:
   WebSocket поверх unix-сокета, две кодировки, `ClientHello/ServerHello`,
   именованные возможности (PR5), правило «незнакомое игнорируется» (PR6) и
   обязательный тест, что сообщение от более новой стороны не роняет соединение.
2. Плагин — **ещё один клиент этого протокола**. Он подключается, представляется
   плагином, предъявляет токен, получает набор возможностей, разрешённых его
   манифестом.
3. Он зовёт то же, что зовёт окно: `Spawn`, `ListSessions`, `Input`,
   `GitStatus`, `CheckProjectPath`, `MoveSession`. Он получает те же
   `Update::Agent`, `Update::Git`, `Update::Map`.
4. Сверх этого — две вещи: `PublishView { view, snapshot }` и входящие
   `PluginAction`. Всё. Контракт плагина = протокол + два сообщения.
5. Второго контракта не существует. Эволюция API — это PR4–PR6, уже
   спроектированные и уже с тестом.
6. Язык любой: на проводе JSON или MessagePack, а `molf schema` (DM22) **уже
   запланирован** — «JSON Schema протокола из тех же типов, для клиента не на
   Rust». То есть машиночитаемое описание контракта у нас будет по плану, а не
   как добавка.
7. Место любое: другая машина — это фаза 2 D24, и она становится бесплатной.
8. Отладка: `molf tap` печатает провод. Для агента, пишущего плагин, это
   идеальный цикл: видно ровно то, что он послал и что получил.
9. Wasm не исчезает, а становится **способом запуска**: компонент, у которого
   вместо сокета импорт-ящик `recv`/`send` с теми же сообщениями. Это буквально
   свободный вариант A, у которого набор писем заменён на уже существующий
   протокол. Переезд плагина между способами запуска не меняет ни строчки у
   автора.
10. Один контракт, три способа запуска: процесс-ребёнок демона (сейчас), wasm в
    демоне (когда нужна песочница), клиент по сети (фаза 2).

## Код автора: задача 3 (swarm)

```python
# swarm.py — плагин на Python. Двадцать минут агенту, ноль сборки.
import asyncio, json, os, subprocess
from molf import connect            # ~150 строк поверх websockets, генерируются из схемы

async def main():
    m = await connect(os.environ["MOLF_SOCKET"], token=os.environ["MOLF_TOKEN"],
                      capabilities=["session.spawn", "session.input", "agent.events",
                                    "plugin.views", "map.projects"])
    q = Queue.load("queue.json")
    views = {}

    # После рестарта демона находим свои сессии по метке, а не по имени (урок herdr).
    alive = {s["tags"].get("swarm"): s["session"]
             for s in (await m.call("ListSessions"))["sessions"] if "swarm" in s["tags"]}
    q.reconcile(alive)

    async def pump():
        while q.running() < cfg("max_parallel", 3):
            t = q.next_pending()
            if not t: return
            if t.new_worktree:                       # обычный subprocess, не импорт
                subprocess.run(["git", "worktree", "add", "-b", t.branch, t.dir()],
                               cwd=q.project, check=True)
            r = await m.call("Spawn", cwd=t.dir(), program=agent_cmd(t.agent)[0],
                             args=agent_cmd(t.agent)[1:], cols=120, rows=40,
                             tags={"swarm": str(t.id)})
            t.session = r["session"]
            await m.send("Input", session=t.session, kind="paste", bytes=t.prompt + "\r")
            await m.call("Attach", session=t.session, interval_ms=1000)  # хвост экрана
            t.state = "running"; q.save()

    async def on(msg):
        k = msg["t"]
        if k == "Agent":                             # источник — хуки агента, DM15
            t = q.by_session(msg["session"])
            if not t: return
            if msg["state"] == "waiting": q.arm_stuck(t, 600)
            if msg["state"] == "done":
                t.diff = subprocess.run(["git", "diff", "--stat"], cwd=t.dir(),
                                        capture_output=True, text=True).stdout
                t.state = "done"; await pump()
        elif k == "Screen":                          # последние 20 строк карточки
            q.by_session(msg["session"]).tail = rows_to_text(msg)[-20:]
        elif k == "PluginAction":
            a, f, v = msg["action"], msg["fields"], msg["view"]
            if a == "add":    q.push(Task.from_form(f)); await pump()
            elif a == "stop":
                t = q.get(f["task"])
                await m.send("Input", session=t.session, kind="key", key="c", mods=["ctrl"])
                asyncio.get_event_loop().call_later(
                    5, lambda: asyncio.create_task(m.call("Kill", session=t.session)))
            elif a == "accept":
                subprocess.run(["git", "merge", q.get(f["task"]).branch], cwd=q.main)
            elif a == "reveal":
                await m.call("PluginReveal", view=v, session=q.get(f["task"]).session)
            elif a == "report":
                open(q.project / "swarm-report.md", "w").write(q.markdown())
        elif k == "PluginViewOpened": views[msg["view"]] = msg["context"]
        elif k == "PluginViewClosed": views.pop(msg["view"], None)   # очередь живёт

        q.save()
        for v in views:
            await m.send("PublishView", view=v, snapshot=q.render(v))

    await pump()
    async for msg in m:                      # единственный цикл, обычный async Python
        await on(msg)

asyncio.run(main())
```

## Код автора: задача 1 (`lsp-diag`), и здесь главное

```python
# lsp-diag.py — обрати внимание на то, чего здесь НЕТ.
# Нет импорта download. Нет импорта spawn с обрамлением Content-Length.
# Нет именованных труб с backoff и linger. Нет fs-watch у хоста. Нет allowlist.
# Всё это — обычные библиотеки Python, которым по десять лет.
import asyncio, hashlib, os, httpx, watchfiles
from pylspclient import LspClient, LspEndpoint      # чужой клиент LSP, как есть
from molf import connect

servers = {}     # worktree -> LspClient. «Один сервер на worktree» — это dict.

async def ensure(m, wt):
    if wt in servers: return servers[wt]
    exe = cfg("server_path") or await install(m)     # см. ниже
    p = await asyncio.create_subprocess_exec(exe, cwd=wt,
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE)
    c = LspClient(LspEndpoint(p))                    # Content-Length ведёт библиотека
    await c.initialize(rootUri=f"file://{wt}")
    c.on("textDocument/publishDiagnostics", lambda d: repaint(m, wt, d))
    asyncio.create_task(watch(m, wt, c))             # слежение за файлами — watchfiles
    servers[wt] = c
    return c

async def install(m):
    async with httpx.AsyncClient(follow_redirects=True) as h:
        rel = (await h.get(GH_LATEST)).json()
        asset = pick(rel, platform.machine(), sys.platform)
        want = (await h.get(asset["sha_url"])).text.split()[0]
        dest, got, total = data_dir() / "server.gz", 0, asset["size"]
        digest = hashlib.sha256()
        async with h.stream("GET", asset["url"]) as r, open(dest, "wb") as f:
            async for chunk in r.aiter_bytes():      # прогресс — свой, три строки
                f.write(chunk); digest.update(chunk); got += len(chunk)
                await m.send("PublishView", view=any_view(), snapshot=progress(got, total))
        assert digest.hexdigest() == want, "sha256 mismatch"
        path = unpack(dest); os.chmod(path, 0o755)
        return path

# Гашение через 60 с после закрытия последней панели — обычный таймер.
def release(wt):
    if not views_on(wt):
        loop.call_later(60, lambda: views_on(wt) or servers.pop(wt).stop())
```

Тридцать пять строк вместо всего слоя H1+H5+P1. Требование 1.2, про которое
`prior-art-complex.md` пишет «ни одного прецедента: пять из пяти отдают LSP
хосту или библиотеке», выполняется **библиотекой**, потому что плагин — процесс,
и библиотеки ему доступны. Требование 1.1 — `httpx` со стримом. Требование
1.3 — `watchfiles`. Требование 1.6 — `try/except` и `call_later`.

## Что видит пользователь

- **Зависание.** Клиент не читает свой сокет → очередь демона на этого клиента
  переполняется → демон помечает «не отвечает», рисует это на панели, предлагает
  убить. Плагин, который молф запустил сам, убивается `SIGKILL`. Плагин на
  другой машине — просто отключается.
- **Падение.** Разрыв соединения. Демон держит последний снимок каждого
  представления (это нужно и так, H14) и показывает его приглушённым с
  «плагин переподключается»; перезапуск по политике манифеста.
- **Обновление.** Новый процесс подключается, объявляет тот же `plugin-id`,
  демон переводит представления на него. Пауза — доли секунды. Сессии, которые
  плагин завёл, принадлежат **демону**, а не плагину (это и так требование H6),
  поэтому агенты не умирают.
- **Три окна.** Как сегодня: представления адресуются в сообщениях. Плюс
  бесплатно: плагин может работать на другой машине, а окна об этом не знают.

## Что невозможно

Гарантировать, что плагин не читает файлы пользователя (без wasm-раннера).
Жёсткие лимиты памяти в процессе демона. «Один файл, который видно, не запуская».
Компиляторная проверка ключей i18n.

## Чем платим

1. **Протокол становится границей доверия.** Сегодня он спроектирован для
   доверенных клиентов (окон). Придётся пройти каждый вызов и ответить, что
   значит «этому клиенту можно»: `Kill` любой сессии? `Shutdown`? `Configure`?
   Форма для этого уже есть — именованные возможности PR5 — но авторизация
   (что *разрешено*) это не то же, что согласование (что *реализовано*), и её
   надо добавить.
2. D4/D5/D43 — как в К3.
3. Установка плагина = установка программы.

## Против гибрида H

- **Проще, и сильно:** нет второго контракта вообще; нет второй истории версий;
  нет четырнадцати возможностей хоста (остаются те, что молф и так отдаёт по
  проводу: сессии, проекты, git, карта); нет труб, обрамителей, политик
  живучести, пачкования; нет «как гость ждёт» как вопроса. Автор пишет на том,
  что знает. Агент пишет по JSON-схеме, которую мы и так публикуем.
- **Хуже:** песочницы нет до появления wasm-раннера; типизация на проводе, а не
  в компиляторе; надо провести авторизацию по вызовам протокола.

**Важная деталь про D43.** Журнал прямо пишет: «никому не удалось держать один
контракт поверх двух механизмов исполнения», и тут же называет исключение —
«orca единственный, у кого один контракт на два тира, и работает это ровно
потому, что **контракт у них — таблица RPC со схемами, а не биндинг одной
среды**». У молфа контракт — таблица RPC со схемами (PR11, `molf schema`). То
есть единственное известное работающее устройство двух тиров у нас уже
построено, только используется пока для окон.

---

# К5. «Два яруса: черновик и релиз»

## Суть

1. Гипотеза: ядро плагина на wasm, «скрипты» на встроенном языке (Lua/Rhai/JS),
   как у WezTerm, Neovim, Hammerspoon.
2. Настоящий довод за встроенный язык — **не «мелкая логика», а отсутствие шага
   сборки**: правка видна за миллисекунды, а не за минуту.
3. Настоящий довод против — два API, две модели прав, две истории версий, и
   обещание авторам, которое назад не забрать. Ровно то, за что свободный отчёт
   отбросил эту ветку, и он прав.
4. Но развилка ложная, и вот почему. Если контракт — сообщения (К4 или
   свободный A), то встроенный язык **не требует второго API**: он требует
   второго *раннера* одного и того же контракта.
5. И даже раннер можно не писать: **JS компилируется в wasm-компонент готовым
   инструментом** (`javy`, JS PDK у Extism — по памяти, не проверял сборкой).
   То есть автор пишет `plugin.js`, `molf plugin install` компилирует его в
   `.wasm` — и получается обычный wasm-компонент, который молф уже умеет
   исполнять.
6. Тогда «один механизм» (D43) цел: механизм по-прежнему один — wasm-компонент.
   Меняется только то, чем автор его породил.
7. Ярусы получаются не по языку, а по **зрелости**: черновик на JS без сборки,
   релиз на Rust с типами — один и тот же контракт, порт, а не переписывание.
8. Молф не тащит в демон ни Lua, ни QuickJS: интерпретатор живёт внутри
   `.wasm`, в песочнице, под теми же лимитами.
9. Права JS-плагина — подмножество прав компонента, потому что это он и есть.
10. Это единственный вариант в документе, который решает проблему сборки, **не
    ломая ни одного закреплённого решения**.

## Код автора: задача 3 (swarm), черновик на JS

```js
// plugin.js — компилируется в plugin.wasm при установке. Правка → секунда.
// Контракт тот же, что у Rust-плагина: письма туда, письма обратно.
export default {
  state: load("queue.json") ?? { tasks: [] },

  async onEvent(ev, m) {
    switch (ev.t) {
      case "Hello":
        this.state.tasks = reconcile(this.state.tasks,
                                     await m.call("ListSessions", { tag: "swarm" }));
        break;
      case "Agent": {
        const t = bySession(this.state, ev.session);
        if (!t) break;
        if (ev.state === "waiting") m.send("Timer", { ms: 600_000, key: `stuck:${t.id}` });
        if (ev.state === "done") {
          t.diff = (await m.call("Run", { cmd: ["git", "diff", "--stat"], cwd: dir(t) })).out;
          t.state = "done";
        }
        break;
      }
      case "Timer":
        if (ev.key.startsWith("stuck:")) mark(this.state, ev.key, "stuck");
        if (ev.key.startsWith("kill:"))  m.send("SessionClose", { session: sess(ev.key) });
        break;
      case "Action":
        if (ev.action === "add")  this.state.tasks.push(fromForm(ev.fields));
        if (ev.action === "stop") {
          const t = get(this.state, ev.fields.task);
          m.send("SessionSignal", { session: t.session, sig: "INT" });
          m.send("Timer", { ms: 5000, key: `kill:${t.id}` });
        }
        if (ev.action === "reveal")
          m.send("Reveal", { view: ev.view, session: get(this.state, ev.fields.task).session });
        break;
    }
    await this.pump(m);
    save("queue.json", this.state);
    for (const v of this.views) m.send("PublishView", { view: v, snapshot: render(this.state, v) });
  },

  async pump(m) {
    while (running(this.state) < settings.max_parallel) {
      const t = nextPending(this.state); if (!t) return;
      if (t.new_worktree)
        await m.call("Run", { cmd: ["git","worktree","add","-b",t.branch,dir(t)], cwd: root });
      t.session = (await m.call("SessionCreate",
        { cwd: dir(t), cmd: agentCmd(t.agent), tags: { swarm: String(t.id) } })).session;
      m.send("SessionSend", { session: t.session, text: t.prompt, submit: true });
      m.send("SessionTail", { session: t.session, lines: 20 });
      t.state = "running";
    }
  },
};
```

## Код автора: задача 5 (docker), тот же плагин, «дорос» до Rust

```rust
// Порт, а не переписывание: сменились типы и синтаксис, форма цикла та же.
// Это и есть проверка гипотезы «два яруса»: если порт — механическая работа,
// ярусы полезны; если переписывание — они вредны.
impl Plugin for Docker {
    fn on_event(&mut self, ev: Event, m: &Mail) {
        match ev {
            Event::Hello { .. } => { self.host = cfg_str("docker_host"); self.wire(m); }
            Event::Config { .. } => { self.host = cfg_str("docker_host"); self.wire(m); }
            Event::Frames { key, frames } => match kind(&key) {
                Kind::Events  => frames.iter().for_each(|f| self.apply(json(f))),
                Kind::Log(c)  => self.logs.entry(c).or_default().extend_capped(frames, 5000),
                Kind::Stat(c) => self.stats.entry(c).or_default().extend_capped(frames, 300),
            },
            Event::ViewOpened { view, .. } => { self.views.insert(view); self.wire(m); }
            Event::ViewClosed { view } => { self.views.remove(&view);
                                            self.picked.remove(&view); self.wire(m); }
            Event::Action { view, id, fields } => match id.as_str() {
                "start" | "stop" | "restart" | "remove" =>
                    m.send(Cmd::Run { cmd: docker(&[&id, &fields.str("c")]), cwd: none() }),
                "shell" => { let s = m.call(Cmd::SessionCreate {
                                 cmd: docker(&["exec","-it",&fields.str("c"),"sh"]), .. });
                             m.send(Cmd::Reveal { view, session: s }); }
                "metric" => { self.picked.entry(view).or_default().toggle(fields.str("c"));
                              self.wire(m); }
                _ => {}
            },
            _ => {}
        }
        for v in &self.views { m.send(Cmd::Publish { view: *v, snapshot: self.render(*v) }); }
    }
}
```

## Оговорка: нативный QuickJS уже пробовали, и он выглядит лучше, чем считалось

В этом же `scratchpad/` лежит `rquickjs_probe/` (rquickjs 0.13, `default-features
= false`): обычный поток ОС, синхронный `Runtime`/`Context`, ручной слив очереди
микрозадач, **`rt.set_memory_limit(16 МиБ)`** и **`rt.set_interrupt_handler`**,
рубящий выполнение по дедлайну. Ни tokio, ни исполнителя. Это значит, что у
нативного JS-яруса есть ровно те два рычага надзора, ради которых берут wasm —
потолок памяти и прерывание счётной петли, — и A6 он не ломает.

То есть довод «второй язык = вторая модель безопасности», которым свободный
отчёт закрыл эту ветку, наполовину неверен: изоляция от файловой системы у
QuickJS есть по построению (в контексте нет ни `require`, ни `fs`, пока их туда
не положили). Остаётся один настоящий довод против — **второй API**, и его
снимает формулировка «один контракт, несколько раннеров». Так что развилка
внутри К5 не «JS или wasm», а «JS внутри wasm (`javy`) или JS рядом с wasm
(`rquickjs`)», и вторая ветка уже наполовину проверена чужими руками.

## Что видит пользователь

Всё как у того механизма, поверх которого ярусы стоят (свободный A/гибрид H или
К4). Отличается одно: **обновление JS-плагина занимает секунду вместо минуты**, и
это единственное, что человек замечает. Зависание — эпоха рубит счётную петлю
внутри QuickJS-компонента ровно так же, как внутри Rust-компонента; в нативном
варианте то же делает `set_interrupt_handler`.

## Что невозможно

Нативные библиотеки из JS-яруса. Производительность (интерпретатор внутри wasm;
для панели это неважно, для разбора 50 МБ логов — важно).

## Чем платим

Вес готового JS-рантайма внутри каждого плагина (по памяти — единицы мегабайт на
`.wasm`; владелец сказал, что вес не аргумент, и здесь это кстати). Зависимость
от чужого инструмента компиляции. И неприятное: если `javy`-подобная сборка
сегодня не выдаёт **компонент** нужной нам версии компонентной модели, весь
пункт разваливается — это надо проверить сборкой до того, как на него опираться.

## Против гибрида H

- **Проще:** ровно одним, но важным: снимает шаг сборки, то есть главное
  препятствие сценария «агент пишет плагин за час». Ничего не ломает.
- **Хуже:** ничем, кроме того, что не решает ни одной другой проблемы H —
  четырнадцать возможностей хоста, трубы, обрамители и надзор остаются как есть.

**Вердикт по направлению 5.** Как архитектура — отбросить (два API не окупаются,
и свободный отчёт прав). Как **упаковка** — взять при любом исходе: это дешёвый
способ получить «плагин за час» без пересмотра D4/D43.

---

# К6. «Нет плагинов»: панель — декларация над `--format json`

## Суть

1. Плагинов как подсистемы нет вовсе: нет установки, нет включения и выключения
   кода, нет песочницы, нет надзора, нет SDK, нет манифестов.
2. Есть четыре вещи, которые ядро и так обязано иметь: **команды**, **хуки**,
   **настройки**, **шаблоны панелей**.
3. Панель — секция в конфиге пользователя: команда, как разбирать её вывод, в
   какой архетип положить, какие действия у строки.
4. Всё богатство приходит из мира, который уже машиночитаем: `gh --json`,
   `docker --format json`, `just --dump --dump-format json`,
   `mise tasks ls --json`, `cargo metadata`, `kubectl -o json`,
   `claude --output-format stream-json`.
5. Долгие вещи — это `mode = "stream"` у источника: `docker events`,
   `docker logs -f`, `cargo watch`, `just --watch`.
6. Действие — запуск команды с подстановкой из выбранной строки, отправка текста
   в сессию, открытие сессии, `reveal`.
7. Хуки — то, что у tmux сделано `set-hook` + `run-shell` и на чём стоит вся его
   экосистема двадцать лет.
8. Родословная прямая: tmux, `gh`, `just`, `jq`, Nushell, git-алиасы. Ни одна из
   этих систем не имеет плагинного рантайма, и у всех есть экосистема.
9. Это лучший из всех вариантов по «агент пишет за час»: агенту не нужно знать
   ничего нового, он пишет `gh pr list --json ...` и тридцать строк TOML.
10. Потолок: то, что не живёт между обновлениями, и то, чего нет в CLI.

## Код автора: задача 5 (docker)

Тот же файл, что в К1, но не «плагин», а секция в `~/.config/molf/config.toml`:
без установки, без идентификатора, без манифеста, без прав — это просто твоя
настройка, как алиас в `.gitconfig`. Приводить второй раз не буду.

## Код автора: задача 3 (swarm) — и честный провал

```toml
# Максимум, который выражается без программы, которая живёт.
[panel.swarm]
kind   = "table"
source = { cmd = ["molf","list","--tag","swarm","--json"], format = "json", every = "1s" }
columns = [ { title-key = "col-task",  path = "tags.swarm" },
            { title-key = "col-agent", path = "agent.state", as = "state" },
            { title-key = "col-name",  path = "name" } ]

[[panel.swarm.action]]
id = "answer"; on = "row"
form = [{ id = "reply", kind = "textarea" }]
send-text = { session = "{row.session}", text = "{form.reply}", submit = true }

[[panel.swarm.action]]
id = "stop"; on = "row"; signal = { session = "{row.session}", sig = "INT" }

[[panel.swarm.action]]
id = "start"; on = "panel"
form = [{ id = "branch", kind = "text" }, { id = "prompt", kind = "textarea" }]
run  = ["sh","-c","""
  git worktree add -b {form.branch} ../wt-{form.branch} &&
  molf spawn --cwd ../wt-{form.branch} --tag swarm:{form.branch} -- claude &&
  molf send --tag swarm:{form.branch} --submit '{form.prompt}'
"""]
```

Что здесь выполняется: 3.1 частично (форма есть, порядок нет, `tasks.yaml` нет),
3.3 частично (статус есть, «застрял 10 минут» нет — некому считать),
3.5 (два окна), 3.6 частично (Ctrl-C есть, «через 5 секунд убей» нет).

Что не выполняется и не может: **очередь**. `max_parallel`, порядок,
восстановление после рестарта, таймауты, `git diff --stat` в карточку, экспорт
отчёта — это состояние, которое кто-то должен держать между обновлениями. Между
запусками команды не живёт ничего.

Значит, честное продолжение К6 — «пусть очередь держит программа, а панель
показывает её вывод». И как только эта программа появилась, ей нужны сессии
молфа, то есть `molf spawn/send/list`, то есть протокол. **Третий раз за
документ дорога приводит в К4.**

## Что видит пользователь

- **Зависание.** Команда не уложилась в таймаут → в панели строка «источник не
  ответил», старые данные остаются с пометкой. Больше ничего не происходит, и
  это правильно.
- **Падение.** Ненулевой код выхода → stderr в панели. Никакого «плагин
  отключён после трёх падений»: нечего отключать.
- **Обновление.** Правка конфига применяется на лету, как любая настройка.
- **Три окна.** Источник дедуплицируется по (команда, cwd, env): три окна на
  одном проекте — один `docker ps` на всех, разные проекты — по одному на
  проект. Автор об этом не думает никогда.

## Что невозможно

Задачи 1 и 3 целиком. Любое состояние между обновлениями. Любой протокол.
Любая реакция быстрее интервала опроса (кроме `mode = "stream"`).

## Чем платим

Потолок. И ещё одним, что стоит назвать: **экосистемы «плагинов» не получится**
— получится экосистема рецептов, которые люди копируют друг у друга из гистов.
Для tmux это оказалось достаточно; для продукта, который хочет каталог
плагинов, — нет.

## Против гибрида H

- **Проще:** на порядок. Ноль кода рантайма, ноль контракта, ноль надзора, ноль
  установки. Три из пяти задач закрываются тридцатью строками TOML каждая.
- **Хуже:** две задачи из пяти не решаются вовсе, и обе — самые интересные.

**Вердикт.** К6 — не конкурент, а **пол**. Он должен быть в молфе при любом
выборе архитектуры плагинов, потому что превращает 60 % реальных желаний
(«покажи мне X таблицей») в двадцать строк конфига без всякого плагина. Тот же
вывод, который `prior-art-complex.md` сделал в идее 4 («не парсить чужое —
спрашивать машиночитаемое»), только доведённый до конца.

---

# К7. «Плагин — источник, а не приложение»

## Суть

Этот вариант меняет не механизм, а **ось спора**. Все шесть кандидатов
обсуждают, как плагин живёт, и молча соглашаются, что панель — это дерево узлов
(арена до 2000 узлов, 128 КиБ, PL11). А если нет?

1. У хоста не словарь узлов, а **закрытый набор архетипов панели**: `list`,
   `table`, `log`, `chart`, `form`, `detail`, плюс `tabs` и `split` для
   композиции. Всё.
2. Плагин не строит дерево. Он отдаёт **строки**: у списка — строки с
   заголовком, подзаголовком, значками, состоянием и действиями; у таблицы —
   ячейки по объявленным колонкам; у лога — строки; у графика — точки.
3. Фильтр, поиск, сортировка, виртуализация, автопрокрутка, пауза, «пусто»,
   выделение, клавиатура, тема, относительное время, склонение чисел — **всё у
   хоста**, одинаково во всех плагинах.
4. Снимок перестаёт быть проблемой. Строки диффятся по ключу; хост уже умеет
   показывать сто тысяч строк, не получая их все (он терминал). Спайк S1
   («стена снимка») перестаёт быть блокирующим.
5. Пользователь получает единообразие: одни и те же клавиши работают в панели
   докера и в панели PR, потому что это одна и та же таблица.
6. Автор получает вдвое меньше работы: «дай строки» вместо «построй интерфейс».
7. LLM получает то, что умеет лучше всего: заполнить массив объектов по схеме.
8. Эволюция аддитивная: новый архетип — новое поле варианта; новый тип колонки
   — новое значение перечисления; старые плагины не ломаются.
9. Прецедент прямой: Raycast (`List`, `Grid`, `Detail`, `Form`,
   `ActionPanel` — и **никакого HTML-люка**), gh-dash, k9s, lazygit.
10. Проверка на наших задачах: 1 — дерево+счётчик, 2 — список+деталь+форма,
    3 — список карточек+форма+хвост лога, 4 — дерево+лог+таблица истории,
    5 — таблица+лог+график. **Пять из пяти ложатся в шесть архетипов.**

## Код автора: задача 3 (swarm), рендер целиком

```rust
// Весь интерфейс плагина. Ни одного узла, ни одной раскладки, ни одного размера.
fn render(&self, v: ViewId) -> Panel {
    Panel::List(List {
        // Хост сам даст поиск, фильтр по состоянию, выделение и прокрутку.
        rows: self.q.tasks.iter().map(|t| Row {
            key:      t.id.to_string(),            // диффится по ключу, не целиком
            title:    t.title.clone(),
            subtitle: Text::key(t.state.i18n_key()),        // ключ каталога, не текст
            badges:   vec![Badge::text(&t.agent), Badge::text(&t.branch)],
            state:    match &t.state {                      // хост красит по теме
                State::Running { .. } => RowState::Busy,
                State::Stuck          => RowState::Warn,
                State::Failed(_)      => RowState::Error,
                State::Done { .. }    => RowState::Ok,
                _                     => RowState::Idle,
            },
            timestamp: t.since,                    // хост сам напишет «3 минуты назад»
                                                   // и сам просклоняет (правило 4 CLAUDE.md)
            detail: Some(Detail::Split(vec![
                Detail::Fields(vec![("branch", &t.branch), ("agent", &t.agent)]),
                Detail::Log { stream: t.tail_stream, follow: true },  // кольцо у хоста
                t.diff.as_ref().map(|d| Detail::Code(d.clone())).into(),
            ])),
            actions: t.available_actions(),        // имена; заголовки — из манифеста
        }).collect(),
        empty:   Text::key("swarm-empty"),
        actions: vec!["add", "stop-all", "report"],
        forms:   vec![Form::named("add", ADD_FIELDS)],   // поля объявлены как настройки
    })
}
```

Двадцать пять строк — и в них нет ни одного решения об интерфейсе. Сравни с
вариантом A, где `repaint` строит `ui::stack([ui::row([...]), ui::tree(...)])` и
где автор отвечает за то, чтобы дерево не превысило 2000 узлов, за коалесинг, за
виртуальное окно списка, за то, что фильтр применён до отправки.

## Код автора: задача 5 (docker), три архетипа

```rust
fn render(&self, v: ViewId) -> Panel {
    let picked = self.picked.get(&v).cloned().unwrap_or_default();
    Panel::Tabs(vec![
        Tab::new("containers", Panel::Table(Table {
            // Колонки объявлены один раз; сортировка и фильтр — у хоста.
            columns: vec![
                Column::text("col-name"),
                Column::state("col-state"),                  // хост знает цвета состояний
                Column::text("col-image"),
                Column::bytes("col-mem"),                    // хост форматирует «1,2 ГиБ»
                Column::relative_time("col-up"),             // хост склоняет
            ],
            rows: self.boxes.values().map(|c| TableRow {
                key: c.id.clone(),
                cells: vec![cell(&c.name), state(c.state), cell(&c.image),
                            bytes(c.mem), time(c.created)],
                actions: vec!["start", "stop", "restart", "remove", "shell", "logs", "metric"],
                selected: picked.contains(&c.id),
            }).collect(),
            sort_default: ("col-name", Asc),
        })),
        // Лог — не строки в снимке, а ссылка на кольцо хоста. Снимок не растёт.
        Tab::new("logs", Panel::Tabs(self.logs.iter()
            .map(|(c, ring)| Tab::new(c, Panel::Log(Log { stream: *ring, follow: true })))
            .collect())),
        Tab::new("metrics", Panel::Chart(Chart {
            window: Duration::from_secs(300),
            series: picked.iter().flat_map(|c| [
                Series::percent(format!("{c} cpu"), self.stats[c].cpu()),
                Series::percent(format!("{c} mem"), self.stats[c].mem()),
            ]).collect(),
        })),
    ])
}
```

## Что видит пользователь

- **Зависание / падение / обновление** — как у механизма, поверх которого стоит.
  Но с одной добавкой: **хост может дорисовать панель без плагина**, потому что
  строки и кольцо лога у него. Панель зависшего плагина не пустеет и не мигает —
  она просто перестаёт обновляться и говорит об этом.
- **Три окна.** Сортировка, фильтр, выделение, прокрутка, раскрытая строка — всё
  это состояние **представления и хоста**, не плагина. Плагин про окна почти не
  знает: он отдаёт одни и те же строки, а «у каждого окна свой фильтр»
  получается само. Это снимает второе из восьми общих понятий §2
  `evaluation.md` («ключ состояния — ресурс, а не view-id»).

## Что невозможно

Своя раскладка. Свой виджет. Панель, которая выглядит не как молф. Плагин,
который хочет холст (график нестандартного вида, диаграмма графа зависимостей из
задачи 4.3 — граф придётся показывать деревом с отступами).

## Чем платим

Потолком выразительности интерфейса — сознательно, как Raycast. И риском: пятый
плагин захочет того, чего в шести архетипах нет. Смягчение дешёвое и с
прецедентом (Zellij): архетип `text` со стилизованными строками — это люк «нарисуй
сам», который закрывает хвост случаев, не открывая дверь целиком.

## Против гибрида H

- **Проще:** снимает H10 и H11 (они становятся не добавками, а частью словаря),
  снимает потолок PL11 и весь спайк S1, снимает коалесинг из забот автора,
  снимает «патчи вместо снимков» как открытый вопрос (строки диффятся по ключу
  сами), снимает «свой парсер SGR» и «виртуальное окно списка».
- **Хуже:** меньше свободы у автора. Всё.

**Это единственный вариант в документе, который ничего не ломает и совмещается
со всеми остальными шестью, включая сам гибрид H.** По отношению выгоды к цене —
первый.

---

# 8. Сводная таблица

Оценка по четырём осям владельца. «Удобство пользователя» — что человек видит,
когда плагин плох. «Удобство автора» — отдельно для человека и для агента,
пишущего по документации за час. «Гибкость» — какие плагины вообще возможны.
«Эволюция» — что происходит с API через год.

| | Удобство пользователя | Удобство автора (человек / агент) | Гибкость | Эволюция API |
|---|---|---|---|---|
| **H — гибрид «ящик и трубы»** (лидер `evaluation.md`) | хорошо: надзор измерен (131–173 мкс), панель «не отвечает» видна, соседи целы; дыра одна — гость в хостовом вызове утекает в демон | средне / **плохо**: `cargo` + `wasm32-wasip2` + WIT; 9–11 невидимых понятий; без окна не проверишь | высокая внутри песочницы: любые чистые крейты, процессы, HTTP; **но только то, что дали 14 импортов** | средне: свой WIT-мир, версии рядом (PL17); ломается всё-или-ничего одним `variant` |
| **К1 декларация** | **отлично**: панели нечем зависнуть, причина ошибки видна дословно | хорошо / средне: нет сборки, но **свой DSL, которого модель не знает** | **низкая**: потолок «покажи и запусти», сложное уезжает в помощника | хорошо: схема, аддитивные поля, валидатор при загрузке |
| **К2 MCP** | хорошо: процесс, `SIGKILL` работает, stderr виден | хорошо / **отлично**: SDK на всех языках, тысячи примеров в обучении | высокая (процесс), **но «плагин командует хостом» в MCP не выражается** | средне: спецификация чужая, меняется без нас |
| **К3 сессия** | **отлично**: надзор ОС, причина падения видна, «убить» той же клавишей; любая TUI-программа работает уже сегодня | хорошо / хорошо: обычная программа, любой язык, ноль SDK | **очень высокая**: всё, что может процесс | хорошо: маленький протокол кадров, растёт полями |
| **К4 клиент демона** | **отлично**: то же, плюс последний снимок держит демон; плагин может жить на другой машине | хорошо / **отлично**: JSON Schema протокола уже в плане (DM22); `molf tap` показывает провод | **очень высокая** | **лучшая**: второго контракта нет; PR4–PR6 уже спроектированы и с тестом |
| **К5 два яруса** | как у механизма-основы | **отлично** / **отлично**: правка за секунду, без сборки | как у основы | хорошо: контракт один, ярусы — упаковка |
| **К6 нет плагинов** | **отлично**: нечему падать и нечего отключать | **отлично** / **отлично**: ничего нового знать не надо | **низкая**: 3 задачи из 5 | **отлично**: это конфиг |
| **К7 источник** | **отлично**: единый интерфейс во всех плагинах; хост дорисует панель мёртвого плагина | **отлично** / **отлично**: «заполни массив по схеме» | ниже по интерфейсу, выше по охвату (делает К6 и К1 применимее) | **отлично**: новый архетип — новое поле варианта |

---

# 9. Топ-3

## Первое место: К7 «источник, а не приложение»

Ставлю первым не потому, что это самая интересная архитектура, а потому, что это
**лучшее отношение выгоды к цене во всём документе, и оно не конфликтует ни с
чем**. Ни один из шести кандидатов `evaluation.md` не переставал бы работать;
гибрид H при этом теряет два добавления (H10, H11 растворяются в словаре), весь
спайк S1 («стена снимка», названный самым важным и не сделанным никем), потолок
PL11, коалесинг как заботу автора, «патчи вместо снимков» как открытый вопрос и
«свой парсер SGR» как требование. Автору становится вдвое меньше работы,
пользователю — единообразнее, генератору — проще некуда.

Цена одна и честная: свободы в интерфейсе меньше. Raycast платит ту же цену
осознанно и держит на ней экосистему в тысячи расширений.

## Второе место: К4 + К3 вместе — «плагин это клиент протокола, запускаемый как сессия»

Это один вариант, а не два: К3 даёт жизненный цикл (демон запускает плагин так
же, как сессию, и всё, что он умеет для сессий, работает даром), К4 даёт
контракт (тот же протокол, что у окна, плюс `PublishView` и `PluginAction`).

Четыре довода, по убыванию веса.

1. **Исчезает не часть сложности, а её источник.** Восемь из четырнадцати
   возможностей хоста (H1, H2, H3, H4, H5, H9, P1, P2) существуют ровно потому,
   что гость не может быть программой. Как только может — это `httpx`,
   `subprocess`, `watchfiles`, `sleep`, `dict`. Самая дорогая часть гибрида H —
   «наибольший объём кода хоста из всех шести» — просто не пишется.
2. **Второго контракта не существует.** У молфа уже есть протокол с
   согласованием возможностей (PR5), правилом «незнакомое игнорируется» (PR6),
   обязательным тестом на сообщение от более новой стороны и планом публиковать
   JSON Schema (`molf schema`, DM22). Плагинный WIT-мир — это вторая история
   версий рядом с первой. Одна лучше двух.
3. **Ответ на все четыре желания владельца — прямой.** Сокеты и либы: да, любые.
   Вес: неважен. Скачать бинарник и запустить: две строки. «Не мёртв между
   вызовами, event loop»: у программы он и есть, и это `main`, а не наша
   выдумка. Ни одно из четырёх не требует объяснений «а вот здесь у нас
   обходной путь».
4. **Надзор не хуже, а лучше в том единственном месте, где у всех дыра.** Гость,
   зависший внутри хостового вызова, не убивается ни в одной из шести моделей и
   утаскивает поток и память внутрь демона (спайк S3, не сделан). Процесс
   убивается `SIGKILL` всегда, кроме `D`-state, и в этом случае утечка остаётся
   в ОС, а не в нашем адресном пространстве.

Плюс подарок, который не стоит ничего: `kind = "tui"` делает панелью любую
TUI-программу. `lazydocker`, `gh dash`, `k9s` — это задачи 5, 2 и часть 4,
закрытые двенадцатью строками манифеста каждая, чужими руками, сегодня.

## Третье место: К6 «нет плагинов» как пол, К5 как упаковка

К6 не конкурент — он **обязательный низ**. Шестьдесят процентов реальных желаний
пользователя это «покажи мне X таблицей и дай две кнопки», и они должны стоить
тридцать строк конфига, а не установки плагина. Три из пяти задач так и
закрываются.

К5 — ответ на вопрос, который важнее, чем кажется: если плагин собирается
`cargo` под `wasm32-wasip2`, сценарий «агент пишет плагин за час» не работает по
причине, не имеющей отношения к архитектуре. Компиляция JS в wasm-компонент
готовым инструментом решает это, **не ломая D4 и D43**, — и её надо проверить
сборкой в первую очередь, потому что она дешевле всего остального в списке.

## Честно: где гибрид H всё равно лучше

Четыре места, и три из них настоящие.

1. **Песочница.** Wasm-плагин не может прочитать `~/.ssh/id_rsa` и не может
   позвонить домой. Плагин-процесс может всё, что может пользователь. Для
   личного одноразового плагина, который написал твой же агент, это не важно
   вовсе. Для **каталога** плагинов, который люди ставят по ссылке из чата, это
   важно решительно: в `prior-art-complex.md` есть Obsidian, который признал
   отсутствие песочницы официально и получил доставку RAT через плагин. Если у
   молфа будет каталог, у него должен быть wasm-ярус. Это главный довод H и он
   один стоит остальных трёх.
2. **«Один бинарник, без Electron».** Плагин на Python тянет Python; на Node —
   Node. Формально это не Electron, а по ощущению пользователя — ровно то, от
   чего молф уходит. Смягчение: `kind = "panel"` не требует интерпретатора,
   если плагин собран в бинарник, а для каталога годится только wasm.
3. **Типы на границе.** WIT и Canonical ABI ловят опечатку компилятором, а
   каталог строк проверяется гейтом при сборке (правило из `CLAUDE.md`). На
   проводе типы проверяются в рантайме, а гейт каталога становится линтом при
   установке. Это шаг назад, и его надо признать.
4. **Стоимость перехода** (не архитектурный довод, но реальный): PL1–PL29,
   D4, D5, D24, D30, D38–D44 написаны под wasm-компонент. Переход — это не
   правка, это переписывание главы спеки и пересмотр решения, принятого в день
   этого разбора.

## Синтез, который я бы предложил владельцу

Не «H или К4», а разложение по слоям, каждый из которых проверяем отдельно:

- **Контракт — один: протокол.** Сообщения `request`/`event` = протокол молфа
  плюс `PublishView`/`PluginAction`. Автор пишет одно и то же независимо от
  способа запуска. D43 («один механизм») при такой формулировке **цел**: один
  механизм — это одна вещь, которую пишет автор, а не одна вещь, которой её
  исполняет демон. И D43 сам назвал условие, при котором два тира работают:
  «контракт — таблица RPC со схемами». У молфа она уже есть.
- **Интерфейс — архетипы (К7).** Закрытый набор, строки вместо дерева.
  Берётся при любом исходе, дешевле всего, отменяет самый важный
  непроведённый спайк.
- **Пол — декларация (К6).** Панель из конфига над `--format json`, без всякого
  плагина.
- **Способы запуска — три, по мере надобности:** процесс-ребёнок демона
  (личные плагины, любой язык, любая TUI-программа); wasm-компонент в демоне
  (каталог, недоверенный код, песочница — ровно гибрид H, но без четырнадцати
  импортов, потому что письма те же); клиент по сети (фаза 2, D24 — бесплатно).
- **JS→wasm (К5)** — упаковка для того, кто не хочет `cargo`.
- **MCP (К2)** — не механизм плагина, а вторая роль молфа: молф как MCP-сервер
  для агентов в сессиях. Отдельная работа, поверх того же протокола.

---

# 10. Что проверить спайком, в порядке дешевизны

1. **`javy`/Extism JS PDK: получается ли из `plugin.js` настоящий
   wasm-компонент** нашей версии компонентной модели, и сколько он весит и
   стоит на старте. Полдня. Если да — сценарий «плагин за час» закрыт, ничего
   не ломая. Запасная ветка на случай «нет» уже наполовину собрана чужими
   руками: `scratchpad/rquickjs_probe/` — синхронный QuickJS на потоке ОС с
   потолком памяти и прерыванием по дедлайну; дописать к нему тот же контракт
   писем и сравнить с `javy` по весу, старту и надзору.
2. **Плагин-процесс, говорящий протоколом молфа** — то самое, чего, по словам
   D43, «не собрано никогда, ни у нас, ни в спайке». Взять `free-spike` или
   `plugin-system/spike`, добавить клиента на Python, открыть панель в двух
   окнах, убить, перезапустить. День. Это единственный способ закрыть посылку
   D43 честно.
3. **Архетипы против дерева (К7).** Собрать таблицу на 5000 строк и лог на
   20 000 и померить: снимок строками с диффом по ключу против арены узлов,
   при 1/3 представлениях. Это и есть спайк S1 из `evaluation.md`, только в
   формулировке, где ответ полезен независимо от исхода.
4. **`kind = "tui"`**: `lazydocker` в панели молфа через наш терминальный
   движок. Полдня, и сразу видно, годится ли «чужая TUI как панель» или это
   красивая идея с плохим ощущением.
5. **Авторизация по вызовам протокола.** Пройти PR11 и ответить на каждый
   вызов, что значит «клиенту-плагину можно». Это не спайк, а час чтения
   таблицы, но без него К4 нельзя обсуждать всерьёз.

---

# 11. Что я не проверял

- **MCP**: `elicitation/create`, `sampling/createMessage`, `roots`,
  `notifications/resources/updated`, `progressToken` — **по памяти**, по
  спецификации не сверял, номер ревизии не называю. Если К2 пойдёт дальше
  обсуждения, всё это надо сверить с текстом спецификации.
- **`javy` / Extism JS PDK** — по памяти. Выдаёт ли готовый инструмент компонент
  (а не модуль) и какой версии — **не проверял**, а на этом держится ветка К5
  «JS внутри wasm». Ветку «JS рядом с wasm» я не мерил тоже, но там есть чужой
  спайк в этом же каталоге: `rquickjs_probe/` — читал исходник, не запускал.
- **`rlimit`/cgroups для процесса-плагина на macOS** — по памяти; на Linux
  уверен, на macOS нет.
- **Ни одного замера.** Все числа в документе — цитаты из `free-spike`
  (5,3–13,3 мкс на обмен, 131–173 мкс на убийство, 135 КБ на инстанцию,
  490 мс на эпоху) и из `evaluation.md`. Своих нет.
- **`references/` не открывал** в этой работе: пользовался разбором в
  `prior-art-complex.md`, который сам помечает, что Orca и herdr читал чужими
  глазами, а половину ссылок автор лично не открывал.
- **Собственные DSL из К1 и К6 не валидировал ничем**: они написаны как
  иллюстрация формы, а не как схема. Пригодность формы для LLM — моё суждение,
  не измерение; измеряется она одним способом — дать модели документацию и
  пять примеров и посчитать долю плагинов, заработавших с первой попытки.
  Это, кстати, дешёвый и очень полезный эксперимент сам по себе.
