# Трей на macOS: доходит ли помощник до WindowServer

**Вопрос** (спека `tray.md` TR7). Помощника `molf --tray` запускает демон,
а демон — процесс после `fork`/`setsid`, которого запустило окно из
Aqua-сессии или из терминала. Получит ли такой помощник доступ к
WindowServer и место в строке меню — или `NSStatusItem` у него будет, а
иконки на экране нет?

**Вывод (2026-09-26).** Да, получит — из обоих мест, откуда его могут
запустить: из процесса, поднятого launchd в Aqua-сессии (`launchctl
bootstrap gui/501`), и из ssh-сессии того же пользователя, у которого есть
консольная сессия. На macOS 26 иконку стороннего приложения рисует не сам
процесс, а Control Center: пока помощник жив, в списке окон WindowServer
появляется одно окно слоя 25 (слой строки меню) шириной 33 пт **в имени
Control Center**, и исчезает вместе с помощником. Поэтому `button.window`
изнутри процесса ничего не доказывает — оно есть всегда, с номером
`4294967296` и `isOnActiveSpace = false`; доказательство — только снаружи,
по списку окон. Тот же список — единственная проба, которая не требует ни
Screen Recording, ни Accessibility, и на ней стоит живой слой на macOS
(`crates/live/src/mac.rs`, TS9). Решение — D132.

## Файлы

| файл | что |
|---|---|
| `src/main.rs` | один бинарник, четыре роли: `--tray` (иконка, цикл событий руками), `--run` (то же под `NSApplication.run`), `--direct` (без форка), `--daemonish` (`fork` + `setsid` + запуск `--tray`, как делает демон) |
| `probe.swift` | что WindowServer считает показанным: окна процесса по pid, все окна слоя 25 (`0`), всё вообще (`-1`) — для diff до и после |
| `log.md` | ход и цифры |

## Как повторить

```sh
cd research/macos-tray && cargo build
swiftc -O -o /tmp/probe probe.swift
/tmp/probe 0                                  # сколько окон у строки меню сейчас
(target/debug/macos-tray-spike --run 12 &); sleep 3; /tmp/probe 0   # на одно больше
SPIKE_LOG=/tmp/spike.log target/debug/macos-tray-spike --daemonish 12; sleep 3; /tmp/probe 0
```

Из Aqua-сессии — plist с `--daemonish` и `launchctl bootstrap gui/$(id -u)`;
в `log.md` он приведён целиком.
