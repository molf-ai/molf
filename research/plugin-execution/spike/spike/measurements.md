# Замеры: что wasmtime 48 и WASI реально умеют сегодня

Дата: 2026-09-13. Машина: Linux x86_64, 24 логических ядра, rustc 1.95.0
(59807616e 2026-04-14), cargo 1.95.0. Сеть есть.

Версии, зафиксированные явно: `wasmtime = "=48.0.1"`, `wasmtime-wasi = "=48.0.1"`,
`wasmtime-wasi-http = "=48.0.1"`, `wit-bindgen = "=0.51.0"` (для p3-гостя `=0.61.1`),
`wasip2 = "2.0.0+wasi-0.2.12"`, `wasip3 = "=0.8.0+wasi-0.3.0"`,
`waki = "0.5.1"`, `wstd = "0.6.8"`.

Профиль гостей (`guests/Cargo.toml`): `opt-level="z"`, `lto=true`,
`panic="abort"`, `strip=true`. Профиль хостов: `opt-level=3`, `strip=true`
(lto выключен — сборка wasmtime с lto занимает минуты, на выводы не влияет).

Все гости собраны под `wasm32-wasip2` и **запущены** хостом, написанным здесь же.

Раскладка: `guests/` — один воркспейс с гостями, `hosts/` — один воркспейс
с хостами, `wit-*/` — WIT-миры.

---

## Сводная таблица

| # | Что проверено | Результат | Размер | Команда |
|---|---|---|---|---|
| 1 | `wasi:http` из гостя напрямую (`wasip2`), HTTPS GET example.com | **работает**, `status=200`, 559 байт тела; TLS делает хост | гость 96 834 B (94,6 KiB) | `hosts/target/release/host-http guests/target/wasm32-wasip2/release/http-raw.wasm https://example.com/` |
| 2 | то же через `waki 0.5.1` (обёртка 2024 года) | **работает**, `status=200` | 200 535 B (195,8 KiB) | та же, `http-waki.wasm` |
| 3 | то же через `wstd 0.6.8` (async-обёртка) | **работает**, `status=200` | 261 747 B (255,6 KiB) | та же, `http-wstd.wasm` |
| 4 | таймаут, заданный гостем (`request-options`) | **работает**: `ErrorCode::ConnectionTimeout` через 301 мс | — | `host-http http-raw.wasm http://192.0.2.1/ 300` |
| 5 | без таймаута к чёрной дыре | висит >20 с — хост обязан ставить свой | — | `host-http http-raw.wasm http://192.0.2.1/` |
| 6 | таймаут, навязанный хостом (`WasiHttpHooks::send_request`) | **работает**: гость просил 5000 мс, хост обрезал до 500 мс | — | `host-http http-raw.wasm http://192.0.2.1/ 5000` |
| 7 | allowlist хоста по имени узла в `send_request` | **работает**: гость получает `ErrorCode::HttpRequestDenied` за 0,84 мс | — | `host-http http-raw.wasm https://example.com/ --allow api.github.com` |
| 8 | `std::net::TcpStream` из гостя wasip2, plaintext GET | **работает**: DNS 1,5 мс, connect 8,9 мс, 868 байт ответа | 149 990 B (146,5 KiB) | `host-base sockets.wasm example.com:80 --net` |
| 9 | сокеты без разрешения | `Permission denied`; `inherit_network()` **недостаточно**, нужен ещё `allow_tcp(true)` | — | `host-base sockets.wasm example.com:80` |
| 10 | `socket_addr_check` как фильтр | **работает** по адресу и виду (`TcpBind`/`TcpConnect`), но видит **IP, не имя** | — | `host-base sockets.wasm example.com:80 --only-port 443` |
| 11 | сокеты под синхронным хостом | **работают**; `Config::async_support` в 48 объявлен `#[deprecated] "no longer has any effect"` | — | см. ниже |
| 12 | блокирующий хост-импорт 100 мс | держит стор 100,08 мс; обычный экспорт — 0,32 мкс | гость 14 183 B | `host-wait block_guest.wasm` |
| 13 | короткий импорт + событие | 59–76 мкс на вызов (вместе с запуском потока) | — | там же |
| 14 | реентерабельность инстанции | `wasm trap: cannot enter component instance` | — | там же |
| 15 | async-импорт на файбере (`func_wrap_async`) | 0,74 мкс на вызов экспорта против 0,32 мкс синхронного → **накладные файбера ≈0,42 мкс** | — | там же |
| 16 | 100 инстанций, повисших внутри async-импорта | 35,4 кБ RSS на инстанцию, создание 1,34 мс на 100, первый poll 4,6 мс, сброс всех 0,12–0,5 мс | — | там же |
| 17 | один поток, 100 плагинов, каждый ждёт 200 мс | **204 мс** вместо 20 с последовательных | — | там же |
| 18 | эпоха прерывает чистый счёт (sync) | trap через 100,4 мс при дедлайне 10 тиков по 10 мс | — | там же |
| 19 | `epoch_deadline_async_yield_and_update` | **работает**: счёт не падает, а уступает | — | там же |
| 20 | эпоха и блокирующий хост-импорт | **не прерывает**: work(500 мс) отработал все 500 мс | — | там же |
| 21 | нативный async компонентной модели: гость `await`-ит импорт, хост зовёт **второй экспорт той же инстанции** | **РАБОТАЕТ**: 5 вызовов `ping` по 7–35 мкс, пока `work` ждёт 300 мс | гость 61 277 B против 13 684 B синхронного близнеца → **+47,6 кБ** | `host-acm async_guest.wasm` |
| 22 | отмена задачи гостя сбросом future | **работает**, инстанция жива, следующий вызов за 47–94 мкс | — | там же |
| 23 | эпоха в concurrency-режиме | **работает**: trap через 50,3 мс | — | там же |
| 24 | блокирующий `pollable.block()` WASI 0.2 внутри concurrent-задачи | **блокирует весь стор**: первый `ping` прошёл только на t+301 мс | — | там же |
| 25 | то же с `add_to_linker_async` + tokio current_thread | **так же блокирует** (t+301 мс) | — | `host-acm async_guest.wasm --wasi-async --tokio` |
| 26 | `add_to_linker_async` без tokio-рантайма | паника `there is no reactor running, must be called from the context of a Tokio 1.x runtime` (`wasmtime-wasi-48.0.1/src/p2/host/clocks.rs:149`) | — | `host-acm async_guest.wasm --wasi-async` |
| 27 | `wasi:http@0.3` (WASI 0.3) из гостя, HTTPS GET | **РАБОТАЕТ**: `status=200 body_bytes=559` за 236 мс, и **6 вызовов `ping` той же инстанции прошли параллельно** (t+0,17 мс … t+101 мс) | гость 115 835 B (113,1 KiB) | `host-p3 p3_guest.wasm https://example.com/` |
| 28 | таргет `wasm32-wasip3` | в списке rustc есть, **prebuilt std нет**: `rustup target add` отказывает, нужен `-Zbuild-std` на nightly. Не нужен: async-ABI и `wasip3`-биндинги собираются под `wasm32-wasip2` | — | `rustup target add wasm32-wasip3` |
| 29 | `wasi:io/streams` как живой stdout дочернего процесса | **работает**: 5 кусков по мере появления за 266 мс; 11,3 МБ за 28,7 мс в 2767 кусках, без потолка в 1 МиБ | гость 54 353 B | `host-proc proc_guest.wasm` |
| 30 | tokio в зависимостях хоста без `wasi-http` | **есть всегда**: `cargo tree -p host-base -i tokio` → `tokio v1.53.1 └── wasmtime-wasi v48.0.1` | — | `cargo tree -p host-base -i tokio` |
| 31 | попытка загнать tokio wasmtime-wasi в один поток (`rt.enter()` у current_thread) | **зависает** (exit 124 по таймауту) | — | `host-base sockets.wasm example.com:80 --net --tokio-current` |

## Размеры

Гости (`wasm32-wasip2`, `opt-level="z"`, `lto`, `panic="abort"`, `strip`):

| Гость | Байт | KiB | Что делает |
|---|---:|---:|---|
| `sync_guest` | 13 684 | 13,4 | 2 экспорта, синхронный импорт — базовая линия |
| `block_guest` | 14 183 | 13,9 | 4 экспорта, синхронные импорты |
| `proc_guest` | 54 353 | 53,1 | читает `input-stream`, выданный хостом |
| `async_guest` | 61 277 | 59,8 | нативный async-ABI, 4 экспорта + `wasip2` часы |
| `http-raw` | 96 834 | 94,6 | `wasi:http` напрямую |
| `p3_guest` | 115 835 | 113,1 | `wasi:http@0.3` через `wasip3` |
| `sockets` | 149 990 | 146,5 | `std::net::TcpStream` + DNS |
| `http-waki` | 200 535 | 195,8 | `wasi:http` через `waki` |
| `http-wstd` | 261 747 | 255,6 | `wasi:http` через `wstd` |

Хосты (`opt-level=3`, `strip=true`, lto выключен):

| Хост | Байт | MiB | Набор |
|---|---:|---:|---|
| `host-base` | 22 321 808 | 21,29 | wasmtime + wasmtime-wasi |
| `host-proc` | 22 495 696 | 21,45 | + `AsyncReadStream`, tokio::process |
| `host-wait` | 22 547 280 | 21,50 | + futures |
| `host-acm` | 24 226 304 | 23,10 | + `component-model-async` |
| `host-http` | 25 599 248 | 24,41 | + `wasmtime-wasi-http` (hyper, rustls, webpki-roots) |
| `host-p3` | 27 904 112 | 26,61 | + wasi p3 + wasi-http p3 |

`wasi:http` стоит хосту **+3,28 МБ** над базой (`host-http` − `host-base`);
нативный async — **+1,90 МБ**; всё вместе с p3 — **+5,58 МБ**.

Размеры сняты сборкой каждого хоста отдельным `-p`. Если собрать все шесть
одной командой, cargo объединяет фичи зависимостей и каждый бинарник
подрастает меньше чем на 0,1 МиБ (`host-base` 21,29 → 21,37 МиБ,
`host-http` 24,41 → 24,50 МиБ); разницы между хостами это не меняет.

---

## Полные прогоны

### 1. `wasi:http` из гостя (`host-http`)

```
$ hosts/target/release/host-http guests/target/wasm32-wasip2/release/http-raw.wasm https://example.com/
threads before engine: 1
threads after linker: 25
HOST-HOOK send_request host=example.com uri=https://example.com/ opts=None
GUEST-OK status=200 headers=9 body_bytes=559 head="<!doctype html><html lang=\"en\"><head><title>Exam"
threads after run: 50
setup=13.648752ms instantiate=97.562µs run=181.872518ms
HOST-OK
	Maximum resident set size (kbytes): 38108
```

Три обёртки дали один и тот же ответ:

```
=== http-raw ===   GUEST-OK status=200 headers=9 body_bytes=559   run=133.33728ms
=== http-waki ===  GUEST-OK status=200 body_bytes=559             run=163.660392ms
=== http-wstd ===  GUEST-OK status=200 OK body_bytes=559          run=175.346536ms
```

TLS: в госте его нет ни в одном случае — ни `ring`, ни `rustls`. Хост
терминирует TLS сам (`wasmtime-wasi-http` фича `default-send-request` →
`rustls` + `tokio-rustls` + `webpki-roots`, см.
`wasmtime-wasi-http-48.0.1/Cargo.toml`).

Хост **не создаёт** tokio-рантайм: `main` в `host-http` его не строит.
Потоки 1 → 25 (параллельная компиляция компонента) → 50 (амбиентный
многопоточный tokio wasmtime-wasi).

Allowlist и таймауты:

```
$ host-http http-raw.wasm https://example.com/ --allow api.github.com
HOST-HOOK send_request host=example.com uri=https://example.com/ opts=None
HOST-HOOK denied by allowlist: example.com
GUEST-ERR response: ErrorCode::HttpRequestDenied
run=843.993µs

$ host-http http-raw.wasm http://192.0.2.1/ 300      # таймаут просит гость
HOST-HOOK send_request host=192.0.2.1 opts=Some(RequestOptions { connect_timeout: Some(300ms), first_byte_timeout: Some(300ms), between_bytes_timeout: None })
GUEST-ERR response after 301.322993ms: ErrorCode::ConnectionTimeout

$ host-http http-raw.wasm http://192.0.2.1/          # без таймаута — висит >20 с

$ host-http http-raw.wasm http://192.0.2.1/ 5000     # хост обрезает до 500 мс
HOST-HOOK clamped options -> Some(RequestOptions { connect_timeout: Some(500ms), first_byte_timeout: Some(500ms), between_bytes_timeout: None })
GUEST-ERR response after 501.466979ms: ErrorCode::ConnectionTimeout
```

Точка перехвата — `WasiHttpHooks::send_request`
(`wasmtime-wasi-http-48.0.1/src/ctx.rs:248`). Хост видит готовый
`http::Request` с URI и `Option<RequestOptions>`, может отказать, подменить
опции или вовсе не ходить в сеть. Рядом: `is_forbidden_header`,
`is_supported_scheme`, `default_scheme` (там же, строки 207–228).

### 2. `wasi:sockets` из гостя (`host-base`)

```
$ host-base sockets.wasm example.com:80 --net
threads before engine: 1
threads after linker: 25 (net=true)
GUEST dns ok in 1.592808ms: [104.20.23.154:80, 172.66.147.243:80, [2606:4700:10::ac42:93f3]:80, [2606:4700:10::6814:179a]:80]
GUEST connect ok in 11.476995ms
GUEST-OK bytes=868 head="HTTP/1.1 200 OK\r\nDate: Sun, 13 Sep 2026 "
setup=18.434639ms instantiate=136.464µs run=36.838612ms
HOST-OK
```

Ловушка: `WasiCtxBuilder::inherit_network()` ставит только разрешающий
`socket_addr_check`; TCP, UDP и DNS — три отдельных выключателя, по умолчанию
`false` (`wasmtime-wasi-48.0.1/src/ctx.rs:390,412,420,428`; проверки в
`src/sockets/mod.rs:88–106`). Без `allow_tcp(true)` гость получает
`Permission denied (os error 2)`.

Фильтр по адресу:

```
$ host-base sockets.wasm example.com:80 --only-port 443
HOST socket_addr_check 0.0.0.0:0 TcpBind -> true
HOST socket_addr_check 172.66.147.243:80 TcpConnect -> false
...
GUEST-ERR connect: Permission denied
```

Фильтру приходит **разрешённый IP**, не имя: DNS уже произошёл отдельным
разрешением (`allow_ip_name_lookup`). Allowlist по домену на этом уровне
невозможен.

Async на хосте для этого не нужен. Более того, `Config::async_support` в
wasmtime 48 помечен `#[deprecated(note = "no longer has any effect")]`
(`wasmtime-48.0.1/src/config.rs:427`) — движок больше не делится на sync и
async, режим выбирается на каждом вызове (`call` против `call_async`).

### 3. Три способа подождать (`host-wait`)

Воспроизводимо между запусками (два прогона подряд):

```
a/sync  ping via call (best of 200)  = 331ns / 321ns
a/sync  work(100ms) held the store   = 100.08578ms / 100.082915ms
a/sync  event-style(100ms) returned  = 75.771µs / 59.08µs

reentrancy: host import tries to call `ping` of the same instance
    REENTER-ERR wasm trap: cannot enter component instance
    outer work returned

b/async ping via call_async (best of 200) = 741ns / 761ns
b/async work(100ms) = 100.15004ms / 100.166401ms

b2: n=100 instantiate+build=1.342712ms first poll=4.89452ms pending=100
    rss 26456 -> 27436 -> 30004 kB  (delta/instance = 35.48 kB)
b2: dropping 100 parked fibers took 177.251µs

b3: 100/100 plugins finished in 204.03568ms on ONE thread (serial would be 20s)

c1: spin trapped after 100.457763ms: wasm trap: interrupt
c2: spin yielded and finished in 1.482924949s
c3: work(500ms) inside a blocking import was NOT interrupted, took 500.10631ms
```

Что из этого следует по пунктам.

- Накладные файбера: 741 нс против 331 нс на вызов экспорта → **≈0,41 мкс**.
- Повисший файбер стоит 35,5 кБ RSS вместе со своим `Store` и инстанцией.
  Настройка `Config::async_stack_size` по умолчанию 2 МиБ
  (`wasmtime-48.0.1/src/config.rs:301,874`), но страницы не коммитятся —
  отсюда 35 кБ, а не 2 МБ.
- Сброс 100 повисших файберов — 0,12–0,5 мс, размотка чистая.
- Один поток обслуживает 100 ждущих плагинов за 204 мс. Рантайм — голый
  `futures::executor::block_on(join_all(..))`, **tokio не создаётся**.
- Эпоха прерывает счёт, но **не** прерывает гостя, стоящего в блокирующем
  хост-импорте (c3) — старая дыра подтверждена на wasmtime 48.

Второй экспорт той же инстанции при повисшем файбере недостижим не только
по договорённости — это отказ компилятора. `examples/reentry_compile_fail.rs`:

```
error[E0499]: cannot borrow `store` as mutable more than once at a time
   |
21 |     let mut parked = Box::pin(work.call_async(&mut store, (100,)));
   |                                               ---------- first mutable borrow occurs here
27 |     let _ = ping.call(&mut store, ());
   |                       ^^^^^^^^^^ second mutable borrow occurs here
```

А хост-импорт, который пытается вызвать экспорт своей же инстанции, получает
`wasm trap: cannot enter component instance`.

### 4. Нативный async компонентной модели (`host-acm`)

WIT (`wit-async/world.wit`) с `async func` и на импорте, и на экспортах.
Гость — `wit-bindgen 0.51`, `async fn work`, цель **`wasm32-wasip2`**.
Хост — `wasmtime` с фичей `component-model-async`, `Config::concurrency_support(true)`,
`Store::run_concurrent`, привод — `futures::executor::block_on` (без tokio).

```
driver: futures::executor (no tokio runtime)
WASI p2 linker: add_to_linker_sync
  ping #0 while work is waiting -> Ok(7) in 77.104µs
  ping #1 while work is waiting -> Ok(7) in 11.381µs
  ping #2 while work is waiting -> Ok(7) in 12.042µs
  ping #3 while work is waiting -> Ok(7) in 38.763µs
  ping #4 while work is waiting -> Ok(7) in 17.603µs
  work(300ms) finished after 300.24154ms -> Ok(300)
total 300.252029ms, work = Ok(300)

cancellation: drop an in-flight guest task
  first poll of work(5s): true
  ping right after cancelling: Ok(7)
  cancel+ping took 94.395µs -> Ok(7)

epoch under concurrency
  spin under epoch: Err(wasm trap: interrupt) after 50.29767ms
```

**Одна инстанция обслужила пять вызовов, пока первая задача ждала.**
Отмена сбросом future работает, инстанция после неё жива. Эпоха сторожит.

Ограничение, которое важнее остального:

```
p2 blocking pollable inside a concurrent task
  p2-wait(300ms) -> true after 301.401240ms
  ping #0 during p2-wait -> true at t+301.411880ms   <-- первый ping только после
  ping #1 during p2-wait -> true at t+351.575389ms
  ...
```

`pollable.block()` из WASI 0.2 (а это ровно то, чем ждут `wasi:http` p2,
`std::net` и `wasi:io/streams`) — обычный хост-импорт, и он **держит весь
стор**, даже когда экспорт объявлен `async`. С `add_to_linker_async` и
tokio-рантаймом картина та же (t+301 мс). Без tokio `add_to_linker_async`
просто падает:

```
thread 'main' panicked at wasmtime-wasi-48.0.1/src/p2/host/clocks.rs:149:43:
there is no reactor running, must be called from the context of a Tokio 1.x runtime
```

Следствие: конкурентность даёт не «async-экспорт», а **конкурентный импорт**
(`func_wrap_concurrent` / `async func` в WIT / WASI 0.3).

### 5. WASI 0.3 целиком (`host-p3`)

Гость: `wasip3 = "=0.8.0"` (биндинги `wasi:*@0.3.0`), `wit-bindgen = "=0.61.1"`,
цель по-прежнему `wasm32-wasip2`. Хост: `wasmtime-wasi` с фичей `p3`,
`wasmtime-wasi-http` с фичей `p3`, плюс `p2::add_to_linker_sync` — потому что
std для `wasm32-wasip2` всё ещё импортирует `wasi:io/poll@0.2` для stdio и
паник (без него: `component imports instance wasi:io/poll@0.2.6, but a matching
implementation was not found`).

```
  ping #0 -> true at t+167.632µs
  ping #1 -> true at t+20.321355ms
  ping #2 -> true at t+40.494112ms
  ping #3 -> true at t+60.718046ms
  ping #4 -> true at t+80.859776ms
  ping #5 -> true at t+100.972121ms
  fetch -> Ok("status=200 body_bytes=559") after 236.649668ms
total 236.662412ms
```

**HTTPS-запрос гостя не мешал другим вызовам той же инстанции.** Это то, чего
не дал p2.

Цена: `wasmtime_wasi_http::p3` требует tokio-рантайма на том потоке, который
крутит future (`default_send_request.rs:66` — `there is no reactor running`).
Хватает `tokio::runtime::Builder::new_current_thread().enable_all()` — один
поток ОС.

Что не получилось и где именно:

- `rustup target add wasm32-wasip3` → `toolchain 'stable-x86_64-unknown-linux-gnu'
  has no prebuilt artifacts available for target 'wasm32-wasip3'`. Сборка
  `cargo build --target wasm32-wasip3` → `can't find crate for core ... consider
  building the standard library from source with -Zbuild-std`. Таргет tier 3.
  **Обойдено**: async-ABI и биндинги `wasi:*@0.3.0` работают из-под
  `wasm32-wasip2`.
- `wit-bindgen 0.62.0` на crates.io не собирается:
  `failed to select a version for the requirement macro-string = "^0.3.0";
  candidate versions found which didn't match: 0.2.0, ...`. Поэтому
  `wasip3 = "=0.8.0"` (он на `wit-bindgen 0.61`), а не `0.9.0`.

### 6. Живой stdout дочернего процесса как `input-stream` (`host-proc`)

WIT:

```wit
interface host {
    use wasi:io/streams@0.2.12.{input-stream};
    spawn: func(cmd: string) -> input-stream;
}
```

Хост оборачивает `tokio::process::Child::stdout` в
`wasmtime_wasi::p2::pipe::AsyncReadStream` (`pipe.rs:150,160` — конструктор
принимает любой `AsyncRead + Send + 'static`) и кладёт в `ResourceTable` как
`DynInputStream`. Гость получает обычный `input-stream` и читает его
`blocking_read`.

```
$ host-proc proc_guest.wasm
guest said: chunks=5 bytes=40 first="chunk 1\n"   (took 266.062672ms)
     # команда: for i in $(seq 1 5); do echo chunk $i; sleep 0.05; done

$ host-proc proc_guest.wasm "head -c 8388608 /dev/urandom | base64"
guest said: chunks=2767 bytes=11331981 first="I+WjK17erDVf/voJnWOkH0BB"   (took 28.656891ms)
```

Пять кусков за 266 мс — то есть по мере появления, а не пачкой в конце.
11,3 МБ прошли потоком; никакого потолка в 1 МиБ нет, потому что байты
никогда не лежат целиком ни у хоста, ни у гостя.

Чем это отличается от «событий кусками»: поток — это **ресурс с обратным
давлением**. Гость сам решает, когда и сколько взять; пока он не читает,
tokio-буфер `AsyncReadStream` заполняется и труба ядра держит писателя. При
событиях хост вынужден сам решать, когда слать, куда складывать
непрочитанное и что делать при переполнении очереди — всё это чужая, ручная
реализация того же, что в потоке уже есть. Плюс к тому у ресурса есть
владение и `drop`: гость закрыл поток — хост узнал; плагин упал — таблица
ресурсов стора уносит поток с собой.

Оговорка: в p2 `blocking_read` держит стор (см. пункт 24 сводной таблицы).
В p3 поток — это `stream<u8>` компонентной модели, читается нативным async,
и не держит.

### 7. tokio в хосте

`wasmtime-wasi` тянет tokio **всегда**, безусловно, вне зависимости от
`wasi-http`:

```
$ cargo tree -p host-base -i tokio
tokio v1.53.1
└── wasmtime-wasi v48.0.1
    └── host-base v0.1.0
```

В `Cargo.toml` wasmtime-wasi 48.0.1 это не optional:
`tokio ^1.51.1 features = ["rt","time","sync","io-std","io-util","rt-multi-thread","net"]`.

Причина в исходнике — `wasmtime-wasi-48.0.1/src/runtime.rs`:

```rust
pub(crate) static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread().enable_time().enable_io().build().unwrap()
});
```

и комментарий в шапке файла: «The implementation of wasmtime-wasi requires a
tokio executor in a way that is deeply tied to its design». Синхронные
шимы зовут `in_tokio(..)`, который при отсутствии текущего хэндла входит в
этот амбиентный **многопоточный** рантайм и делает `block_on`.

Попытка загнать его в один поток своим `current_thread` рантаймом через
`rt.enter()` **зависает**:

```
$ host-base sockets.wasm example.com:80 --net --tokio-current
entering a current_thread tokio runtime
threads before engine: 1
threads after linker: 25 (net=true)
   # дальше ничего; exit=124 по таймауту
```

Иначе говоря: **A6 («демон без tokio») уже нарушено сегодняшним спайком
lifecycle-spike** — он линкует `wasmtime-wasi` и, как только гость тронет
любой WASI-импорт, поднимет 24-поточный tokio. Вопрос не в том, брать ли
tokio, а в том, признать ли его и управлять им.

---

## Где что лежит

```
spike/
  measurements.md          — этот файл
  wit-wait/world.wit       — мир для опыта «три способа подождать»
  wit-async/world.wit      — мир с `async func` (нативный async-ABI)
  wit-sync2/world.wit      — синхронный близнец того же мира (для дельты размера)
  wit-p3/world.wit         — мир для опыта с wasi:http@0.3
  wit-proc/                — мир с `use wasi:io/streams.{input-stream}` + deps/io.wit
  guests/                  — воркспейс гостей (профиль как в спеке)
    http-raw/ http-waki/ http-wstd/ sockets/ block-guest/
    async-guest/ sync-guest/ p3-guest/ proc-guest/
  hosts/                   — воркспейс хостов
    host-http/  — wasi:http, hooks, allowlist, таймауты
    host-base/  — база + wasi:sockets + socket_addr_check + --tokio-current
    host-wait/  — sync / fiber / event, эпохи, 100 повисших файберов
      examples/reentry_compile_fail.rs — доказательство отказом компилятора
    host-acm/   — нативный async-ABI, конкурентные экспорты, отмена
    host-p3/    — WASI 0.3: wasi:http@0.3 + конкурентный ping
    host-proc/  — stdout процесса как wasi:io input-stream
```

Сборка (из `spike/`):

```sh
cd guests && cargo build --release --target wasm32-wasip2 \
    -p http-raw -p http-waki -p http-wstd -p sockets -p block-guest \
    -p async-guest -p sync-guest -p p3-guest -p proc-guest
cd ../hosts && cargo build --release \
    -p host-http -p host-base -p host-wait -p host-acm -p host-p3 -p host-proc
```
