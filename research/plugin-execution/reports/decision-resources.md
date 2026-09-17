# Ресурсы демона для wasm-плагина: решение

Дизайн, а не обзор. Что демон даёт плагину, в какой форме, кто чем владеет,
что переживает панику, обновление плагина и перезапуск демона.

Основания: `tasks.md` (пять задач), `owner-positions.md` (плагины только на
Rust, процессы запускает плагин через хост, централизованное логирование),
`red-team.md` 2.3/2.5/(в)-2 (усыновление без состояния протокола; «именованный
ресурс + лимиты у хоста, политика в SDK»), `prior-art-complex.md` (Zed
`download-file`, Tauri `CommandEvent`, Emacs filter/sentinel, Nushell
`StreamMessage`/`plugin_gc`, herdr `SCM_RIGHTS`/`--resume`),
`skeptic-component-model.md` §1 (кадры через границу стоят единицы микросекунд;
дорого не это, а снимок), `docs/spec/plugins.md` PL22–PL29, `docs/spec/daemon.md`
DM8–DM15, `docs/spec/state.md` ST4.

---

## 0. Решение одной страницей

**Восемь правил, из которых выводится всё остальное.**

1. **Ресурс — не поток байт, а запрос плюс события.** `spawn` возвращается за
   микросекунды и отдаёт номер; кадры, прогресс, изменения файлов, тики и
   завершения приходят событиями в тот же ящик, что и события интерфейса.
   Гость не ждёт никогда (PL3). Форма одна на все шесть подсистем, и она
   одинаково ложится и на ящик (`recv`/`send`), и на файбер с экспортами.
2. **Обрамление — у хоста.** `raw | lines | content-length | json-lines`.
   Плагин получает кадр, а не байты. Это снимает с каждого автора стейтфул-парсер
   с буфером между чанками (Emacs платит за него `jsonrpc--process-filter`,
   модель 1 — функцией `read_lsp` с ловушкой «`read(n)` отдаёт **до** n»).
3. **У потока есть приёмник, и приёмников четыре:** `discard`, `log(channel)`
   (кольцо у хоста, видно человеку, байты в гостя не заходят — это и есть
   централизованное логирование, требование владельца №2), `frames(framing)`,
   `file`. «В сессию» отдельным приёмником **не делается** — см. §2.4.
4. **Метка — это обещание пережить.** Ресурс без `tag` умирает вместе с
   поколением runtime, как сегодня. Ресурс с `tag` переживает панику и
   обновление плагина. Одно понятие, а не два срока жизни и таблица исключений.
5. **Что делать с меткой в новом поколении, автор объявляет при запуске**
   (`on-adopt: keep | restart | kill`), а не решает после. Для протоколов с
   состоянием (`content-length`, `json-lines`) умолчание — `restart`, потому
   что усыновляется файловый дескриптор, а не состояние протокола
   (red-team 2.3), и обещание «переживёт» не должно быть ложью.
6. **Политика — в SDK, лимиты и именование — в хосте** (red-team (в)-2).
   Backoff, linger 60 с, рефкаунт представлений, reconnect, дебаунс — сорок
   строк общего кода SDK поверх таймера. В хосте только то, чего в SDK
   сделать нельзя: метка, переживающая перезагрузку кода; сборка бесхозного;
   лимиты; журнал.
7. **Разрушающая короткая команда имеет ключ идемпотентности**, и ключ —
   единственная вещь, которую автор не может сделать сам: у него нет записи
   на диск, атомарной с запуском процесса.
8. **Ограничение видно.** Превышение лимита возвращает `limit(retry-after)`,
   зажигает метку на панели («плагин ограничен: спавнов 30/мин») и пишет
   строку в журнал. Тишины нет нигде: ни при потере кадров, ни при усечении,
   ни при гашении бесхозного.

Что этим **не** вводится: ни `wasi:sockets`, ни `wasi:io/streams` у гостя, ни
реестра желаемого состояния, ни словаря политик, который будет расти
(«перезапускать при коде ≠ 0», «не чаще пяти раз в час» — это `if` в SDK).

---

## 1. Общая форма

### 1.1 Запрос и событие

| | |
|---|---|
| **запрос** | импорт, возвращается за микросекунды, отдаёт `u64`-номер или ошибку |
| **событие** | запись в ящике плагина; несёт номер ресурса, по которому автор находит своё |

Ни один импорт не блокируется дольше системного вызова. Это сохраняет PL3 и
PL29 («висит операция, а не плагин») и делает решение независимым от того, чем
кончится открытый вопрос A (ящик против файбера): в ящике то же самое едет
сообщениями, в файбере SDK превращает пару «запрос + событие» в `await`.

### 1.2 Владелец и метка — две разные оси

- **Владелец** (`owner`: `invocation | view | plugin`) — кто отменяет. Семантика
  PL22/PL25 сохраняется без изменений: умер владелец — эффект отменён.
- **Метка** (`tag: option<string>`) — переживает ли ресурс смену поколения
  runtime. Только для `owner = plugin`: метка на эффекте вызова или
  представления — ошибка `invalid` (вызов не переживает поколение по построению,
  обещать нечего).

Метка уникальна в пределах плагина. `spawn` с занятой меткой возвращает
`tag-taken(proc)` — **и это не отказ, а находка**: «rust-analyzer на этом
worktree уже живёт, вот он». Классический провал «два окна — два сервера»
(red-team 2.5, первый пункт) чинится не рефкаунтом в плагине, а тем, что
дедупликация лежит в одном месте у хоста.

### 1.3 Канал журнала

`log.open(name, cap-lines) -> channel` — кольцо строк у хоста, разобранное его
же терминальным движком (`research/terminal-engine`), с именем
`plugin:<id>/<name>`. Куда его девать:

- приёмник потока процесса (`sink::log`) — байты идут из трубы в кольцо и в
  гостя не заходят вообще;
- `log.write(channel, level, text)` — собственные строки плагина;
- узел снимка `log { channel, filter, follow, paused }` — окно рисует кольцо,
  прокрутка и поиск у хоста, снимок остаётся крошечным.

Это разом закрывает требование владельца №2 (видеть в интерфейсе логи плагинов
и запущенных ими процессов), «стену снимка» из обеих моделей (240–600 КБ на
кадр × окна) и вечную ловушку «никто не дренирует stderr, сервер встал на
полной трубе» — при `sink::log` дренирует хост, всегда.

---

## 2. Процесс

### 2.1 Запуск

```
spawn(owner, {
  cmd:   { program, args, cwd?, env, env-inherit },
  stdin: bool,                     // труба к stdin
  out:   sink,  err: sink,         // discard | log(ch) | frames(framing) | file
  overflow: stall | drop-oldest,   // что делать, когда гость не читает кадры
  group: bool,                     // своя группа процессов (setpgid)
  tag:   option<string>,           // обещание пережить поколение
  on-adopt: keep | restart | kill,
  replay-frames: u16,              // сколько последних кадров хост держит для keep
  label: string                    // подпись для журнала и инвентаря
}) -> result<proc, error>
```

- `write(proc, bytes) -> u32` — сколько байт принято. Буфер stdin 256 КиБ; когда
  полон, принимается меньше запрошенного (или ноль), и по опустошению приходит
  `proc-writable`. Это единственная форма обратного давления «гость → процесс»,
  и она не требует ни `output-stream`, ни блокировки.
- `close-stdin(proc)` — отдельно от `signal`, потому что для половины программ
  EOF на stdin и есть «заканчивай».
- `signal(proc, sig, group)` — `group = true` шлёт группе. Без группы `sh -c`
  оставляет детей сиротами, и «отмена» становится ложью (задача 4.3).
- события: `proc-started { proc, pid }`, `proc-frame { proc, stream, seq, bytes }`,
  `proc-lagged { proc, stream, dropped }`, `proc-writable { proc }`,
  `proc-exit { proc, code?, signal?, cancelled, reason }`.

**`cancelled` считает хост.** Если процесс умер от сигнала, который послал сам
плагин, в событии стоит `cancelled = true`. Это снимает ловушку «после SIGTERM
код 143, и без своего флага это станет `failed`» — модель 1 держала для неё
поле `cancelling` в каждом запуске.

### 2.2 Обрамление

| `framing` | кадр | для чего |
|---|---|---|
| `raw` | кусок как пришёл | вывод, который плагин сам не разбирает |
| `lines` | строка без `\n`, `\r\n` схлопывается | `docker stats`, вывод сборки |
| `content-length` | тело сообщения LSP/DAP | задача 1 |
| `json-lines` | одна строка = один кадр, хост **не** парсит JSON | `docker events`, `--output-format stream-json` агентов |

Хост не разбирает содержимое кадра: `json-lines` — это `lines` с обещанием, что
кадр самодостаточен (нужно для усыновления и для `stall`). Разбор JSON остаётся
в плагине — типов хост не знает (тот же довод, что у `.json()` в PL29).

Потолок кадра `frame_max_bytes` = 8 МиБ. Кадр больше потолка — протокол уже
порван, пересинхронизироваться нечем: поток закрывается с
`proc-exit { reason: frame-too-large }`, строка в журнал, метка на панели.

### 2.3 Обратное давление: что если плагин не читает кадры

Буфер на поток: 256 КиБ или 512 кадров, что кончится раньше. Дальше — по
`overflow`:

- **`stall`** (умолчание для `content-length` и `json-lines`): хост перестаёт
  читать трубу. Труба ОС заполняется, процесс встаёт в `write`. Данные не
  теряются — для протокола это единственно верное поведение. В инвентаре
  появляется `stalled 4.2 s`.
- **`drop-oldest`** (умолчание для `raw` и `lines`): старые кадры выбрасываются,
  приходит `proc-lagged { dropped }`. Для живого вывода это правильно: лучше
  потерять строки, чем остановить сборку.

Зависание `stall` ограничено не таймером трубы, а сторожем поколения: плагин,
не читающий ящик, умирает за секунды (PL9), и дальше работает правило метки
(§3). Отдельной политики «убить процесс, если гость молчит N с» не вводится —
она бы срабатывала ровно там, где сторож уже сработал.

### 2.4 Чего нет: приёмника «в сессию»

Задание называет четыре приёмника, включая «в сессию». Я его **не делаю** и
объясняю, чем заменяю.

Сессия molf — это PTY плюс движок плюс история (DM8). «Вывод процесса в сессию»
означал бы либо писать чужие байты в экран программы, которая их не выводила
(бессмыслица для человека и для `screen-tail`), либо заводить второй сорт
сессий — «сессия без программы», у которой нет ни `cwd`, ни foreground-процесса,
ни агента, ни правил дома P5–P6.

Вместо этого: `sessions.create` принимает **тот же тип `command`**, что `spawn`.
Автор, которому нужен живой вывод для человека, меняет одну строку:

```
cx.process().spawn(owner, Spawn { cmd, out: Sink::Log(ch), .. })   // разбираю сам
cx.sessions().create(owner, Create { cmd, name, tags })            // смотрит человек
```

Это ровно граница PL26 («PTY меняет поведение программы; что человек должен
видеть живьём, запускается сессией») и требование 4.2 «нажатие „в терминал“ =
та же команда сессией molf» — одна запись `command`, два адресата.

### 2.5 Разовый `run` как сахар

```
run(owner, cmd, { stdin?, timeout-ms?, once?, label }) -> job
→ job-done { job, code?, stdout, stderr, truncated, cancelled, timed-out, replayed }
```

Это сегодняшний PL26 без изменений, плюс поле `once` (§4). Внутри хоста — тот же
`spawn` с приёмниками «в память до потолка»; отдельного кода нет. Числа PL26
сохраняются: таймаут 30 с / потолок 600 с, вывод 1 МиБ на поток, при
переполнении `truncated`, обе трубы дочитываются, отмена — `SIGTERM` группе,
через 2 с `SIGKILL`.

### 2.6 Поведение

| | |
|---|---|
| **заморозка гостя** | процессы работают; `stall`/`drop-oldest` по потоку; `log`-приёмники не останавливаются никогда |
| **паника** | без метки — убит (`SIGTERM` группе, через 2 с `SIGKILL`, трубы дочитаны); с меткой — по `on-adopt` |
| **обновление плагина** | то же, что паника; отличие только в том, что это планово и есть окно усыновления |
| **рестарт демона** | умирают все (ST4); строка в журнале на каждую живую метку |
| **видит человек** | инвентарь в карточке плагина: `rust-analyzer • lsp:/home/me/p • 14 мин • 2 МиБ • кнопка «погасить»`; журнал импортов: программа, аргументы, cwd, код выхода |
| **снимается с автора** | стейтфул-парсер обрамления (~60 строк), дренаж stderr, кольцо строк и его вытеснение, группа процессов и эскалация сигналов, отличение отмены от падения, дедупликация «один сервер на worktree» |

---

## 3. Владение и жизнь

### 3.1 Метка и усыновление

При смене поколения (паника, `Restart`, новый артефакт) хост проходит по
помеченным ресурсам плагина и **сам** делает то, что объявлено в `on-adopt`:

| `on-adopt` | что делает хост | кому |
|---|---|---|
| `keep` | ничего; буфер кадров сохраняется (до `replay-frames`) | потоки без состояния: `docker events`, `logs -f`, скачивание, вотчер |
| `restart` | гасит и запускает заново той же командой, метка сохраняется | протоколы с состоянием: LSP, любой JSON-RPC с сессией |
| `kill` | гасит, метку освобождает | «переживи панику, но не переживай обновление кода» |

Новое поколение получает в `started`:

```
started { generation, cold: bool, pending: list<invocation>,
          resources: list<{ id, kind, tag, label, since-ms, state }> }
state = alive | restarted | killed | lost
```

Плагин не «усыновляет» вручную — он **узнаёт**, что хост уже сделал, и
досылает то, что положено: после `restarted` — заново `initialize` и `didOpen`;
после `alive` — ничего. Отдельного вызова `adopt` нет намеренно: он
существовал бы только для того, чтобы автор мог его забыть, а забытый `adopt`
— это молчаливо погашенный сервер или вечный сирота.

**Честно про то, чего усыновление не даёт.** Усыновляется дескриптор, а не
состояние протокола (red-team 2.3). Поэтому `restart` — умолчание для
`content-length`/`json-lines`, и в типе это видно автору, а не выясняется в
бою. Автор, который держит своё состояние на диске, ставит `keep` и
получает `replay-frames` последних кадров, чтобы досинхронизироваться. Экономия
`keep` для rust-analyzer невозможна и не обещается: переиндексация при
обновлении плагина — заявленная цена, а не сюрприз.

### 3.2 Бесхозные: сборка, а не idle-gc

Гасится **бесхозный**, а не простаивающий:

- метка с `on-adopt: keep`, которую новое поколение не назвало ни в одном
  вызове в течение `adopt_grace_ms` (умолчание 10 000) — гасится, строка в
  журнал, метка на панели («погашен процесс без владельца: `lsp:/home/me/p`»);
- плагин выключен человеком, удалён или у него отозвано право `process` —
  гасятся немедленно (PL15 это уже говорит про живые операции);
- демон завершается — гасятся, снимков процессов не бывает (ST4).

**Idle-GC по бездействию (как `plugin_gc` у Nushell) в хост не кладётся.**
Довод: «погаси сервер через 60 с после закрытия последней панели» — это не
сборка мусора, а продуктовое правило конкретного плагина, и правильных
вариантов у него минимум четыре («и прошло N с», «и нет незавершённых
запросов», «кроме watch-режима», «никогда, если это Docker events»). В хосте
это первое поле будущего словаря политик; в SDK это `cx.timer().after(60_000,
tag)` и три строки. Nushell гасит **плагин целиком**, а не отдельный ресурс, и
там это осмысленно, потому что плагин — процесс; у нас гасить плагин не надо,
он стоит 35 КБ.

### 3.3 Рестарт демона

Процессы не переживают (ST4, D19: восстанавливаются каталог, экран и новая
оболочка — не процесс). Плагин узнаёт об этом двумя способами, оба дешёвые:

1. `started { cold: true, resources: [ { tag, state: lost, label } ] }` — хост
   помнит **список меток** прошлого запуска (он лежит рядом с журналом, а не в
   памяти) и честно говорит «эти были живы и потеряны».
2. `once`-журнал (§4) переживает рестарт и отвечает на вопрос «а моя разрушающая
   команда успела?».

Человек видит в карточке плагина: «после перезапуска демона потеряны:
rust-analyzer (`lsp:/home/me/p`), docker events (`events`)». Не тишина.

---

## 4. Разрушающие короткие команды: ключ идемпотентности

```
run(owner, cmd, { once: Some("wt:17"), .. }) -> job
lookup-once(key) -> option<completion>
```

Семантика:

| состояние ключа | что возвращает `run` |
|---|---|
| неизвестен | запускает, записывает `started` в журнал ключей **до** `exec` |
| выполняется | номер той же операции (дедупликация: две панели, один `merge`) |
| завершён | записанное завершение немедленно, `replayed = true` |
| прерван рестартом демона | завершение с `reason: daemon-restart`, `code = None` |

Журнал ключей — `state/plugins/<id>/once.log`, append-only, атомарная запись,
128 записей на плагин, TTL 24 ч, ключ до 128 байт. Пишется дважды на команду
(до запуска и после завершения) — два `write` + `fsync` на разрушающую
команду, которая и так делает `git worktree add`.

**Нужно ли это в v1.** Да, и это не вкусовщина: **ключ — единственная вещь в
этом документе, которую автор не может сделать сам**. Чтобы плагин записал «я
начинаю `wt:17`» атомарно с запуском процесса, ему нужна запись на диск,
которая не может разъехаться с `exec`, — а между его `fs::write` и хостовым
`spawn` всегда есть окно, в которое укладывается трап. Документированная
дисциплина здесь не работает по построению: она отказывает ровно в том
единственном случае, ради которого написана (смерть посреди дела). Цена в
демоне — файл, карта и две записи; ~80 строк, ноль когда `once` не передан.

Ограничение области: только `run` (короткая захваченная команда), не `spawn`.
У долгого процесса нет «завершилась ли она» — у него есть метка и §3.

Что снимается с автора: вопрос «а `git worktree add` успел до того, как меня
уронили» перестаёт быть неразрешимым. Что **не** снимается: хост не знает, что
такое «мутация», и не угадывает ключ по имени команды (PL25 уже это говорит) —
ключ выбирает автор из намерения (`wt:<task-id>`, `merge:<pr>`).

---

## 5. Скачивание

```
download.start(owner, {
  url, dest, unpack: none | gzip | tar-gz | tar-zst | zip,
  sha256: option<string>, executable: bool, resume: bool,
  headers, tag: option<string>, label
}) -> dl
download.cancel(dl)
→ download-progress { dl, done, total?, bytes-per-sec }     // не чаще 4 Гц, у хоста
→ download-done { dl, path, sha256, bytes, cancelled, error? }
```

- **Байты мимо памяти гостя** — иначе 200 МБ при `StoreLimits` 64 МБ это трап,
  а sha256 в госте — 3200 синхронных чтений по 64 КБ (арифметика модели 2).
  Хеш считает хост потоково, по ходу записи.
- **Атомарность и `executable` одним полем.** Качаем в `dest.part`, сверяем
  хеш, при `unpack` распаковываем во временный каталог, ставим права,
  переименовываем. Промежуточного состояния «файл на месте, но битый» или
  «распакован, но не исполняемый» не существует. У Zed это два вызова
  (`download-file`, `make-file-executable`) и окно между ними — наш вариант
  строго проще для автора и строго безопаснее.
- **Распаковка проверяется**: путь с `..`, абсолютный путь, символическая
  ссылка наружу — отказ `invalid("unsafe entry")`. Zip slip — не теория.
- **Темп прогресса ограничивает хост** (4 Гц). При 200 МБ и чанке 64 КБ наивный
  поток дал бы 3200 событий; ориентир взят у tmux (`%subscription-changed` не
  чаще раза в секунду) и у требования 1.1, которому нужна полоска, а не
  телеметрия.
- **`resume`**: при повторном запросе с тем же `dest` и `resume: true` хост
  досылает `Range`; сервер, проигнорировавший `Range`, → качаем с нуля и
  говорим об этом в первом `download-progress` (`resumed: false`). Отмена с
  `resume: true` оставляет `.part`, без — убирает.
- **Allowlist и редиректы**: хост из `net` манифеста (PL15), редирект
  проверяется заново (PL29 уже это требует), не больше 5 редиректов. Релизы
  GitHub редиректят на CDN — значит в манифесте обязаны стоять оба хоста, и это
  видно человеку.
- **Метка**: скачивание помечается как `keep` — 200-мегабайтный архив не должен
  начинаться заново из-за того, что автор выкатил новый билд плагина.

| | |
|---|---|
| заморозка | качается дальше; события копятся до потолка очереди, прогресс сливается (последний побеждает) |
| паника / обновление | с меткой — продолжается, новое поколение видит её в `started` и досмотрит `download-done`; без метки — отменяется, `.part` убирается |
| рестарт демона | потеряно; `.part` остаётся, следующий `start` с `resume` его подхватит |
| видит человек | строка в инвентаре с процентами и кнопкой «отменить»; журнал: хост, размер, хеш сошёлся или нет |
| снимается с автора | HTTP-клиент, TLS, редиректы, `Range`, sha256, gzip/tar/zip, права, атомарное переименование, защита от zip slip, троттлинг прогресса |

---

## 6. Слежение за файлами

```
watch.start(owner, { root, include: list<glob>, exclude: list<glob>,
                     debounce-ms, default-excludes: bool, tag? }) -> watcher
watch.stop(watcher)
→ watch-batch { watcher, changes: list<{ path, kind: created|modified|removed }>, dropped }
→ watch-degraded { watcher, reason: too-many-dirs | platform-limit, mode: polling }
```

- **Пачками и с дебаунсом у хоста** (умолчание 300 мс). Гость не будится на
  файл: `cargo build` в `target/` — это тысячи событий в секунду.
- **Умолчания исключений** (`default-excludes: true`, применяются поверх
  авторских): `.git/`, `target/`, `node_modules/`, `.venv/`, `__pycache__/`,
  `dist/`, `build/`, `.direnv/`, `.next/`, `*.swp`, `*.tmp`, `*~`, `#*#`,
  `.DS_Store`. Это не удобство: без них вотчер на rust-проекте — это inotify на
  40 тыс. каталогов и событие на каждый объектный файл. Автор может выключить
  умолчания одним полем, но по умолчанию он их не пишет и не забывает.
- **Лимиты inotify честные.** inotify на Linux не рекурсивен: хост обходит
  дерево и ставит watch на каталог. Потолок `watch_dirs_per_plugin` = 20 000.
  Превышение — **не тишина и не отказ**: `watch-degraded` и переход на опрос
  совпадающих с `include` путей раз в 2 с; события той же формы. На macOS
  FSEvents рекурсивен, деградации обычно нет. В карточке плагина — строка
  «слежение ограничено: 20 000 каталогов, режим опроса».
- `root` — только из объявленных каталогов (PL15).
- Лимит `watches_per_plugin` = 4. Задаче 1 нужен один на worktree; трёх окон на
  двух worktree это не касается — вотчер ключуется worktree, как и всё
  остальное.

| | |
|---|---|
| заморозка | пачки копятся до потолка, дальше сливаются в одну с `dropped` |
| паника / обновление | без метки — снят; с меткой и `keep` — продолжает, первая пачка нового поколения содержит накопленное |
| рестарт демона | снят; плагин заводит заново |
| снимается с автора | рекурсивный обход, дебаунс, склейка переименований, умолчания исключений, платформенные лимиты |

---

## 7. Таймер

```
timer.after(ms, tag: string) -> timer
timer.every(ms, tag: string) -> timer
timer.cancel(timer)
→ timer-fired { timer, tag, ticks-skipped }
```

- Метка здесь — **авторская строка в событии**, не «переживи поколение»:
  таймер стоит ноль и восстанавливается строкой кода, переживать ему нечего.
  Таймеры умирают с поколением. (Единственное место в документе, где слово
  «метка» значит другое, и поле поэтому названо так же, как в событии.)
- `every` **не копит тики**: если гость занят, пропущенные схлопываются и
  приходит `ticks-skipped`. Иначе замороженный плагин получает шторм после
  разморозки — классический способ превратить лаг в зависание.
- Минимальный период 50 мс, `timers_per_plugin` = 32.
- Это обобщение PL27 `control.wake-after(ms)`: одного будильника мало, когда у
  плагина одновременно linger на двух worktree, backoff на трёх соединениях и
  фоновое обновление раз в 60 с.

**Ради чего он вообще есть.** Таймер — несущая конструкция правила «политика в
SDK». Backoff (1, 2, 4 … 60), linger 60 с после закрытия последней панели,
дебаунс перезапуска в watch-режиме, «offline, N минут назад», пауза при
исчерпании rate limit — всё это в хосте было бы пятью полями политики, а в SDK
это сорок строк поверх `after`.

---

## 8. Сессии

Расширение PL27, а не новый механизм. Сессия принадлежит демону, переживает
плагин и рестарт демона (DM13/ST3 восстанавливают каталог и экран), и **никогда
не гасится вслед за плагином**: это работа человека.

```
sessions.create(owner, { cmd: command, name?, tags: list<tuple<string,string>>,
                         reuse-tag: option<string> }) -> session
sessions.list({ tags: list<tuple<string,string>>, mine: bool }) -> list<session-info>
sessions.info(session) -> option<session-info>
sessions.send-text(owner, session, text, submit)
sessions.send-signal(owner, session, sig)          // Ctrl-C = int
sessions.close(owner, session, force)
sessions.tail(session, lines, hz-cap) -> sub       // подписка
sessions.tail-once(session, lines) -> list<string>
→ session-tail { session, lines, revision, dropped, at-ms }
→ agent { session, state: started|waiting|done, source: hooks|heuristic, at-ms }
```

- **Метки сессии переживают всё** и лежат в реестре демона рядом с домом и
  именем. Это урок herdr и Orca: находить своё надо по устойчивому ключу от
  хоста, а не по имени («`swarm-task-3`» ломается, как только человек
  переименовал вкладку). `sessions.list(tags)` — и задача 3.2 («после старта
  плагин находит свои сессии») решается двумя строками.
- `reuse-tag` — тот же приём, что `tag-taken` у процессов: если сессия с такой
  меткой жива, возвращается она, новая не создаётся.
- **`tail` с потолком частоты у хоста** (умолчание 4 Гц, потолок 10). Спиннер
  агента даёт 30 обновлений в секунду; tmux не зря ограничивает свои подписки
  одним разом в секунду. Пропущенные кадры не копятся: `revision` растёт,
  `dropped` говорит сколько, событие всегда содержит **текущий** хвост.
- **Метка свежести** — две штуки, и они разные:
  `session-tail.at-ms` + `revision` отвечают «насколько стар этот хвост»;
  `agent.source` отвечает «насколько этому верить»: `hooks` — факт от Claude
  Code через шим (DM15), `heuristic` — имя foreground-процесса. Плагин задачи 3
  обязан различать: по `heuristic` нельзя писать «агент завис 10 минут» — можно
  только «похоже, что».
- Право `sessions:input` на `send-signal` то же, что на `send-text`: послать
  `Ctrl-C` и послать `"\x03"` — одно и то же, разделять права смысла нет.

| | |
|---|---|
| заморозка / паника / обновление | сессия не меняется вообще; подписка `tail` без метки снимается |
| рестарт демона | сессия восстанавливается (D19), процесс в ней — нет; агент начинается заново (ST3); метки сохраняются |
| видит человек | сессия, созданная плагином, помечена в списке именем плагина — сирота атрибутируема |
| снимается с автора | поиск своего после рестарта, ограничение темпа хвоста, различение «факт от хука» и «догадка по имени процесса» |

---

## 9. Секреты и настройки

### 9.1 Секреты

```
secrets.get(key) -> option<string>
secrets.set(key, value)
secrets.delete(key)
secrets.list-keys() -> list<string>
```

- **Хранилище демона, не папка плагина**: `state/secrets/<plugin-id>.json`,
  права 0600, каталог 0700. Папка данных плагина предоткрыта в WASI — значит
  токен, положенный туда, читается любым процессом плагина и попадает в
  бэкапы вместе с кэшем. Разделение хранилищ — единственный способ сказать
  «секреты не там же, где мусор».
- **Почему файл, а не keyring ОС.** Демон живёт headless (в том числе на
  сервере по ssh, фаза 2), где keyring не разблокирован и `Secret Service` не
  поднят; `gh`, `docker`, `npm` по той же причине хранят токены файлом 0600.
  Keyring — настройка `plugins.secrets.backend = file | keyring`, но не
  умолчание. Это допущение, помеченное как допущение.
- **В SDK тип, который не проговаривается.** `Secret` печатает `Secret(***)`
  в `Debug` и `Display`, не сериализуется (`Serialize` не реализован),
  единственный выход — `expose()` с `#[must_use]`. Отсутствие `Debug` вовсе —
  хуже: автор обходит его через `format!("{}", s.0)`, а это ровно то, что
  надо было запретить.
- **Хост тоже молчит**: значение секрета не пишется в журнал никогда;
  `secrets.get` журналируется как «прочитан ключ `gh-token`»; значения
  переменных окружения с именами `*TOKEN*|*SECRET*|*KEY*|*PASSWORD*` в журнале
  импортов маскируются при запуске процесса; тела HTTP не пишутся (PL29).
- Потолки: 64 ключа, 8 КиБ на значение.

### 9.2 Настройки

Типизированные геттеры (S16) остаются: `config.get-string/bool/int/float/
string-list(path) -> option<T>` по `plugins.<id>.*`, событие `config` с
секцией целиком при изменении. Добавляется ровно одно:

```
host.platform() -> { os, arch }        // выбрать ассет релиза без запуска uname
host.paths() -> { data, cache, state } // предоткрытые каталоги плагина
```

Без `platform` задача 1.1 вынуждена запускать процесс ради `uname -sm` (и на
Windows не работает); это мелочь, но она общая — её просили обе модели.

---

## 10. Лимиты и видимость

Секция `plugins` в `daemon.json` (S17, PL28). Числа — допущение, стартовая
точка для нагрузочной проверки.

| ключ | значение | при превышении |
|---|---|---|
| `processes_per_plugin` | 8 долгих | `limit(retry-after)` до запуска |
| `jobs_per_plugin` | 8 коротких `run` | `limit` |
| `processes_total` | 32 | `limit` |
| `spawns_per_minute` | 30 | `limit(retry-after)` |
| `requests_per_minute` | 120 | `limit(retry-after)` |
| `downloads_per_plugin` | 2 одновременно | `limit` |
| `watches_per_plugin` / `watch_dirs_per_plugin` | 4 / 20 000 | `limit` / `watch-degraded` |
| `timers_per_plugin` | 32 | `limit` |
| `sessions_created_per_minute` | 6 | `limit` |
| `stream_buffer_bytes` / `stream_buffer_frames` | 256 КиБ / 512 на поток | `stall` или `proc-lagged` |
| `frame_max_bytes` | 8 МиБ | поток закрыт, `frame-too-large` |
| `once_entries` / `once_ttl` | 128 / 24 ч | вытеснение старых |
| `secrets_keys` / `secrets_value_bytes` | 64 / 8 КиБ | `limit` |
| `adopt_grace_ms` | 10 000 | бесхозное гасится |

Три правила, без которых таблица бессмысленна:

1. **Ограничение видно.** `limit` возвращается импортом (не тишина, не `Ok`),
   на панели плагина хост рисует свою метку «плагин ограничен: спавнов 30/мин,
   повтор через 12 с», строка идёт в журнал. Один раз в минуту — уведомление,
   не на каждое событие.
2. **Бюджет не обнуляется паникой.** Счётчики темпа живут на плагине, а не на
   поколении: иначе крэш-петля — это способ обойти лимит, и самый вредный
   плагин получает больше всех.
3. **Инвентарь.** Карточка плагина показывает живые ресурсы (вид, метка,
   подпись, возраст, буфер, `stalled`) и даёт «погасить» по одному и всё
   сразу. Это то, чего нет ни у кого из прецедентов и что делает разговор с
   пользователем про зависший плагин возможным.

---

## 11. WIT-эскиз

Форма — запрос и событие. Если контракт окажется ящиком, те же записи ездят
сообщениями `send`/`recv`; переписывается связывание, не модель.

```wit
package molf:resources@0.1.0;

interface common {
  type proc = u64;  type job = u64;    type dl = u64;      type watcher = u64;
  type timer = u64; type session = u64; type channel = u64;
  variant owner { invocation(u64), view(u64), plugin }
  record command { program: string, args: list<string>,
                   cwd: option<string>,                  // из объявленных каталогов (PL15)
                   env: list<tuple<string, string>>, env-inherit: bool }
  enum framing { raw, lines, content-length, json-lines }
  record file-sink { path: string, append: bool, max-bytes: u64 }
  variant sink { discard, log(channel), frames(framing), file(file-sink) }
  enum overflow { stall, drop-oldest }     // что делать, когда гость не читает
  enum on-adopt { keep, restart, kill }    // что хост сделает с меткой в новом поколении
  enum signal { hup, int, term, kill, usr1, usr2 }
  variant error {
    denied(string),   // право не объявлено или отозвано человеком
    limit(u32),       // через сколько мс пробовать снова
    tag-taken(u64),   // метка занята живым ресурсом — вот его номер
    no-such(u64), invalid(string), io(string),
  }
}

interface process {
  use common.{owner, command, sink, overflow, on-adopt, signal, proc, job, error};
  record spawn-req { cmd: command, stdin: bool, out: sink, err: sink,
                     overflow: overflow, group: bool, tag: option<string>,
                     on-adopt: on-adopt, replay-frames: u16, label: string }
  record run-req { cmd: command, stdin: option<list<u8>>, timeout-ms: option<u32>,
                   once: option<string>, label: string }
  record completion { id: u64, code: option<s32>, signal: option<signal>,
                      stdout: list<u8>, stderr: list<u8>, truncated: bool,
                      cancelled: bool, timed-out: bool, replayed: bool }
  spawn:       func(o: owner, r: spawn-req) -> result<proc, error>;
  write:       func(p: proc, bytes: list<u8>) -> result<u32, error>;   // принято байт
  close-stdin: func(p: proc) -> result<_, error>;
  signal-proc: func(p: proc, s: signal, group: bool) -> result<_, error>;
  run:         func(o: owner, r: run-req) -> result<job, error>;
  lookup-once: func(key: string) -> option<completion>;
}

interface download {
  use common.{owner, dl, error};
  enum unpack { none, gzip, tar-gz, tar-zst, zip }
  record req { url: string, dest: string, unpack: unpack, sha256: option<string>,
               executable: bool, resume: bool, headers: list<tuple<string, string>>,
               tag: option<string>, label: string }
  start:  func(o: owner, r: req) -> result<dl, error>;
  cancel: func(d: dl) -> result<_, error>;
}

interface watch {
  use common.{owner, watcher, error};
  record req { root: string, include: list<string>, exclude: list<string>,
               debounce-ms: u32, default-excludes: bool, tag: option<string> }
  start: func(o: owner, r: req) -> result<watcher, error>;
  stop:  func(w: watcher) -> result<_, error>;
}

interface timer {
  use common.{timer, error};
  after:  func(ms: u32, tag: string) -> result<timer, error>;
  every:  func(ms: u32, tag: string) -> result<timer, error>;   // тики схлопываются
  cancel: func(t: timer) -> result<_, error>;
}

interface log {
  use common.{channel, error};
  enum level { trace, debug, info, warn, error }
  open:  func(name: string, cap-lines: u32) -> result<channel, error>;
  write: func(c: channel, l: level, text: string);
  clear: func(c: channel);
}

interface sessions {
  use common.{owner, command, session, signal, error};
  record create-req { cmd: command, name: option<string>,
                      tags: list<tuple<string, string>>, reuse-tag: option<string> }
  record info { id: session, name: string, cwd: string, alive: bool,
                by-plugin: bool, tags: list<tuple<string, string>> }
  create:      func(o: owner, r: create-req) -> result<session, error>;
  list:        func(tags: list<tuple<string, string>>, mine: bool) -> list<info>;
  info-of:     func(s: session) -> option<info>;
  send-text:   func(o: owner, s: session, text: string, submit: bool) -> result<_, error>;
  send-signal: func(o: owner, s: session, sig: signal) -> result<_, error>;
  close:       func(o: owner, s: session, force: bool) -> result<_, error>;
  tail:        func(s: session, lines: u32, hz-cap: u8) -> result<u64, error>;
  tail-once:   func(s: session, lines: u32) -> list<string>;
  untail:      func(sub: u64);
}

interface secrets {          // хранилище демона, не папка плагина; в SDK — тип Secret
  use common.{error};
  get: func(key: string) -> option<string>;
  set: func(key: string, value: string) -> result<_, error>;
  delete: func(key: string) -> result<_, error>;
  list-keys: func() -> list<string>;
}

interface host {
  record platform { os: string, arch: string }
  record paths { data: string, cache: string, state: string }
  platform-of: func() -> platform;
  paths-of: func() -> paths;
}

interface events {
  use common.{proc, dl, watcher, timer, session, signal};
  use process.{completion};
  enum stream { stdout, stderr }
  enum res-kind { process, download, watcher }
  enum res-state { alive, restarted, killed, lost }
  enum change-kind { created, modified, removed }
  enum agent-state { started, waiting, done }
  enum agent-source { hooks, heuristic }
  record live { id: u64, kind: res-kind, tag: string, label: string,
                since-ms: u64, state: res-state }
  record started { generation: u64, cold: bool, pending: list<u64>, resources: list<live> }
  record frame { p: proc, s: stream, seq: u64, bytes: list<u8> }
  record lagged { p: proc, s: stream, dropped: u32 }
  record exited { p: proc, code: option<s32>, sig: option<signal>,
                  cancelled: bool, reason: string }
  record progress { d: dl, done: u64, total: option<u64>, bytes-per-sec: u64, resumed: bool }
  record downloaded { d: dl, path: string, sha256: string, bytes: u64,
                      cancelled: bool, error: option<string> }
  record batch { w: watcher, changes: list<tuple<string, change-kind>>, dropped: u32 }
  record degraded { w: watcher, reason: string, polling: bool }
  record tick { t: timer, tag: string, ticks-skipped: u32 }
  record tail-lines { s: session, lines: list<string>, revision: u64,
                      dropped: u32, at-ms: u64 }
  record agent-ev { s: session, state: agent-state, source: agent-source, at-ms: u64 }
  record throttled { what: string, retry-after-ms: u32 }
  variant event {
    plugin-started(started), proc-started(proc), proc-frame(frame), proc-lagged(lagged),
    proc-writable(proc), proc-exit(exited), job-done(completion),
    download-progress(progress), download-done(downloaded),
    watch-batch(batch), watch-degraded(degraded), timer-fired(tick),
    session-tail(tail-lines), agent(agent-ev), limited(throttled),
    ext(u32, list<u8>),   // запасной случай: добавить вариант потом нельзя (red-team 2.8)
  }
}
```

---

## 12. Проверка на задачах

### Задача 1: rust-analyzer, `Content-Length`

```rust
// один сервер на worktree: дедупликацию делает хост меткой, а не рефкаунт в плагине
let key = format!("lsp:{}", wt.canonical());
let p = match cx.process().spawn(Spawn {
        cmd: cmd(&bin).cwd(&wt).env("RA_LOG", "error"),
        stdin: true,
        out: Sink::Frames(Framing::ContentLength),  // кадры, не байты: парсера нет
        err: Sink::Log(log_ch),                     // stderr дренирует хост — сервер не встанет
        overflow: Overflow::Stall,                  // кадр протокола терять нельзя
        group: true, tag: Some(key.clone()),
        on_adopt: OnAdopt::Restart,                 // stateful: честный перезапуск, не ложь
        label: "rust-analyzer" }) {
    Ok(p) => { cx.process().write(p, &rpc(initialize(&wt)))?; p }   // Content-Length ставит SDK
    Err(Error::TagTaken(live)) => live,                             // второе окно — тот же сервер
    Err(e) => return self.fail(e),
};
// события
Ev::ProcFrame { p, bytes, .. } => match rpc::parse(&bytes)? {
    Msg::PublishDiagnostics(d) => self.diags.apply(d),              // коалесинг 200 мс — в SDK
    Msg::Result { id, .. }     => self.pending.resolve(id),
},
Ev::ProcExit { p, cancelled: false, .. } => {                       // упал сам
    self.server = Dead; cx.timer().after(self.backoff.next(), &format!("redial:{key}"));
}
Ev::TimerFired { tag } if tag == format!("redial:{key}") => self.start_server(&wt),
Ev::ViewClosed { .. } if self.refs(&wt) == 0 =>                     // linger 60 с — в SDK
    { cx.timer().after(60_000, &format!("linger:{key}")); }
Ev::TimerFired { tag } if tag == format!("linger:{key}") && self.refs(&wt) == 0 =>
    { cx.process().signal(p, Sig::Term, true); }
Ev::PluginStarted { resources, .. } => for r in resources {         // после паники/обновления
    if r.tag.starts_with("lsp:") && r.state == Restarted { self.reinit(&r); }   // initialize + didOpen
},
```

Требования 1.2, 1.3, 1.5, 1.6, 1.7 закрыты без костылей; обрамление, дренаж
stderr, дедупликация сервера и «переживи обновление» — не авторский код.

### Задача 4: живой вывод в узел-лог хоста

```rust
let ch = cx.log().open(&format!("run:{run}"), 2000);        // кольцо у хоста, 2000 строк
let p = cx.process().spawn(Spawn {
        cmd: cmd("sh").args(["-lc", &recipe.line]).cwd(&proj).envs(dotenv_and_settings),
        stdin: true,                                        // поле «отправить в stdin»
        out: Sink::Log(ch), err: Sink::Log(ch),              // байты в гостя не заходят ни разу
        overflow: Overflow::DropOldest,                      // лог — не протокол: рвать нельзя
        group: true, tag: None, label: &recipe.name })?;
// снимок: 40 байт вместо 240 КБ, прокрутка/поиск/автопрокрутка — у окна
node::log { channel: ch, filter: &view.query, follow: view.follow, paused: view.paused }
// отмена честная: SIGTERM группе, через 3 с SIGKILL, вывод дочитывается хостом
Ev::Action { id: "cancel", .. } => { cx.process().signal(p, Sig::Term, true);
                                     cx.timer().after(3_000, &format!("kill:{run}")); }
Ev::TimerFired { tag } if tag == format!("kill:{run}") => cx.process().signal(p, Sig::Kill, true),
Ev::ProcExit { cancelled, code, .. } => {                    // 143 не станет «failed»:
    self.finish(run, if cancelled { Cancelled }              // отмену считает хост
                     else if code == Some(0) { Ok } else { Failed(code) });
    self.next_level();                                       // топология графа — в плагине
}
// watch-режим
let w = cx.watch().start(&proj, &["src/**/*.rs"], &[], 300, true)?;   // умолчания исключений: target/ и т.д.
Ev::WatchBatch { .. } => self.restart(run),                  // дебаунс уже сделан хостом
```

Требование 4.7 «вывод не дублируется в памяти плагина» выполняется буквально:
его там нет ни разу. Требование 4.2 «свой парсер SGR» — честно **не**
выполняется: красит хост своим терминальным движком; считаю это улучшением и
выношу владельцу (§14).

### Задача 5: `docker events` и `docker logs -f` через CLI

```rust
// транспорт — CLI: DOCKER_HOST, контексты, TLS и ssh:// достаются даром;
// unix-сокета в WASI нет, а свой HTTP/1.1 в госте решал бы простую часть задачи
let ev = cx.process().spawn(Spawn {
        cmd: cmd("docker").args(["events", "--format", "{{json .}}"]).env("DOCKER_HOST", &cfg.host),
        stdin: false,
        out: Sink::Frames(Framing::JsonLines),   // строка = кадр; JSON разбирает плагин
        err: Sink::Log(err_ch),
        overflow: Overflow::Stall, group: false,
        tag: Some("events".into()), on_adopt: OnAdopt::Keep,   // состояния протокола нет — живёт дальше
        label: "docker events" })?;
Ev::ProcFrame { p, bytes, .. } if p == ev => self.apply(serde_json::from_slice(&bytes)?),
Ev::ProcExit  { p, .. }        if p == ev =>                    // соединение оборвалось
    cx.timer().after(self.backoff.next(), "redial:events"),      // backoff — в SDK
// логи контейнера: человеку, не плагину
let lch = cx.log().open(&format!("logs:{id}"), 5000);
cx.process().spawn(Spawn { cmd: cmd("docker").args(["logs", "-f", "--tail", "5000", &id]),
        out: Sink::Log(lch), err: Sink::Log(lch), overflow: Overflow::DropOldest,
        tag: Some(format!("logs:{id}")), on_adopt: OnAdopt::Keep, label: "docker logs" })?;
// метрики: кадрами, окно 5 минут в плагине (300 точек × 2 значения — 4,8 КБ)
let st = cx.process().spawn(Spawn { cmd: cmd("docker").args(["stats", "--format", "{{json .}}"])
        .args(&self.selected), out: Sink::Frames(Framing::JsonLines), tag: Some("stats".into()), .. })?;
Ev::ProcFrame { p, bytes, .. } if p == st => self.ring.push(parse_stats(&bytes)?),
// exec -it — сессия, а не процесс: тот же тип command, другой адресат
Ev::Action { id: "exec", .. } => { let s = cx.sessions().create(owner,
        Create { cmd: cmd("docker").args(["exec", "-it", &id, "sh"]),
                 tags: vec![("docker".into(), id.clone())], ..})?;
    cx.window().reveal_session(owner, s); }
// смена DOCKER_HOST: гасим по меткам, поднимаем заново
Ev::Config(c) => { for t in ["events", "stats"] { cx.process().signal_by_tag(t, Sig::Term, false); } }
```

Требование 5.4 «мультиплексированный формат Docker с 8-байтным заголовком»
через CLI **не** выполняется — `docker logs -f` уже разделил потоки, заголовков
нет. Считаю это выигрышем (§14), но помечаю как расхождение с буквой задачи.

---

## 13. Что у демона, что у плагина, что у SDK

| Тема | Демон (хост) | Плагин (автор) | SDK |
|---|---|---|---|
| Процесс | `fork/exec`, группы, сигналы и эскалация, дренаж труб, `cancelled` вместо кода 143 | что запустить, что послать в stdin | `cmd()`-билдер, `Drop` = отмена |
| Обрамление | `raw/lines/content-length/json-lines`, потолок кадра | разбор содержимого кадра | `Content-Length` на запись, типы JSON-RPC |
| Обратное давление | буфер, `stall` или `drop-oldest`, `proc-lagged` | выбор политики одним полем | умолчание по обрамлению |
| Журнал | кольцо строк, ANSI, поиск, прокрутка, узел `log` | имя канала и уровни | `cx.log()` |
| Метка и усыновление | уникальность, `tag-taken`, `on-adopt`, `started.resources` | выбрать ключ и `on-adopt` | `reinit` по `restarted`, спавн-или-найди |
| Бесхозное | гашение после `adopt_grace_ms`, строка в журнал | — | — |
| Разрушающее | журнал ключей на диске, дедупликация, воспроизведение итога | выбрать ключ из намерения | `run_once(key, cmd)` |
| Скачивание | HTTP, TLS, редиректы, `Range`, sha256, распаковка, права, атомарность, темп прогресса | url, dest, тип архива, хеш | прогресс в модель, отмена |
| Слежение | обход, inotify/FSEvents, дебаунс, умолчания исключений, деградация | корень и маски | склейка пачек, перезапуск по дебаунсу |
| Таймер | будильники, схлопывание тиков | когда и с какой меткой | backoff, linger, рефкаунт, дебаунс, «N минут назад» |
| Сессии | PTY, реестр, метки, дом, хвост с потолком частоты, агент из хуков | что запустить, какие метки | поиск своего, различение `hooks`/`heuristic` |
| Секреты | хранилище 0600 вне папки плагина, маскирование в журнале | какие ключи | тип `Secret` без внятного `Debug`, `expose()` |
| Настройки | типизированные геттеры, событие изменения | схема своей секции | десериализация в свою структуру |
| Лимиты | счёт, `limit(retry-after)`, метка на панели, инвентарь, кнопка «погасить» | — | повтор по `retry-after`, а не петля |

---

## 14. Что отвергнуто и почему

- **`wasi:io/streams` и `wasi:sockets` гостю.** Отвергнуто: поток байт требует
  от гостя реактора или блокировки, а обрамление всё равно приходится писать
  каждому автору. Кадры плюс события дают то же самое тремя хостами из трёх
  (Tauri `CommandEvent`, Emacs filter/sentinel, Neovim `jobstart`), и это
  ложится на существующую событийную модель без единого нового понятия.
  Unix-сокет (`/var/run/docker.sock`) не даётся: задача 5 решается CLI, а
  право на этот сокет — право root на машине, замаскированное под «подключиться».
- **Трубы с политикой (кандидат B из red-team).** Отвергнуто по 2.5: словарь
  политик растёт, `retain_only` гасит молча по стухшему списку, новая политика
  = релиз демона. Взято только то, чего в SDK не сделать: имя и лимиты.
- **Ручной `adopt` в новом поколении.** Отвергнут: его можно забыть, и забытый
  `adopt` — это либо мёртвая панель при живом сервере, либо вечный сирота. Хост
  делает объявленное сам и рассказывает, что сделал.
- **Idle-GC в хосте (`plugin_gc` Nushell).** Отвергнут как политика: правильных
  вариантов «когда гасить» минимум четыре. Оставлена только сборка бесхозного.
- **Приёмник «в сессию».** Отвергнут: это второй сорт сессий без `cwd`, агента
  и правил дома. Заменён общим типом `command` у `spawn` и `sessions.create`.
- **Keyring как умолчание для секретов.** Отвергнут: демон живёт headless.
  Файл 0600 — то, что делают `gh`, `docker`, `npm`; keyring — настройка.
- **LSP-клиент в ядре (вариант Zed/Lapce).** Отвергнут для v1: редактора у нас
  нет, клиент нужен ровно одному плагину. `content-length` у хоста стоит
  двадцать строк и обслуживает любой JSON-RPC, а не только LSP.

## 15. Что выносится владельцу

1. **Свой парсер SGR в плагине (4.2) и 8-байтный мультиплекс Docker (5.4)** при
   этом дизайне не выполняются буквально: красит и разделяет хост. Считаю это
   улучшением (иначе 400 КБ/с через границу и 240 КБ на кадр), но это
   расхождение с текстом задач, и оно должно быть подтверждено, а не решено
   мной.
2. **`keep` для LSP не спасает от переиндексации** — усыновляется дескриптор,
   не состояние протокола. Если цена переиндексации при обновлении плагина
   неприемлема, единственный выход — LSP-клиент в ядре (вариант B из
   `prior-art`), и это отдельное большое решение.
3. **Числа PL28 меняются**: процессов на плагин 4 → 8 долгих плюс 8 коротких.
   Основание — задача 5 (events + stats + N вкладок логов) не помещается в 4.
4. **Секреты и `once`-журнал добавляют демону durable-состояние** (два новых
   файла в `state/`), а спека сегодня говорит «плагины стартуют чистыми».
   Это сознательное исключение из ST-раздела, его надо записать решением.
