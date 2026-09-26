# Журнал

## 2026-09-26

**Стенд.** MacBook (M1, macOS 26.6.2), пользователь залогинен в консоль;
всё делается по ssh с другой машины. Xcode 26, rustup 1.95.0; objc2 0.6.4,
objc2-app-kit 0.3.2 — те же версии, что в `Cargo.lock` продукта (их тянет
GPUI).

**Первая проба — изнутри процесса.** `--direct`, `--daemonish` из ssh и
`--daemonish` из launchd-задания в домене `gui/501` дали одно и то же:
`NSStatusItem` создаётся, `button.window` есть, `windowNumber =
4294967296`, `isVisible = true`, `isOnActiveSpace = false`. Ничего не
различает — значит, ничего не доказывает.

**Вторая проба — снаружи.** `CGWindowListCopyWindowInfo(onScreenOnly)` из
Swift-скрипта: до запуска у слоя 25 десять окон, все в имени Control
Center (pid 1319); пока спайк жив — одиннадцать, новое шириной 33 пт при
x = 928, левее прочих; после выхода — снова десять. Одинаково для `--run`
(`NSApplication.run`), `--direct` и `--daemonish` из Aqua-сессии, и — что
не ожидалось — из ssh-сессии тоже: `launchctl managername` там говорит
`Background`, но консольная сессия того же пользователя есть, и
WindowServer процесс пускает. (Так же ведёт себя и окно GPUI, запущенное
из ssh: оно на экране, слой 0, в имени `molf`.)

**Почему окно чужое.** На macOS 26 AppKit держит `NSStatusItem` сценой, и
рисует её Control Center — то, о чём говорит orca в
`appkit-scene-mutation.ts`: изменение элемента изнутри вызова AppKit
блокирует главный поток на FrontBoardServices. Отсюда правило реализации:
все изменения иконки — блоками на главной очереди (`dispatch_async`), не
из action-методов.

**Что не проверено.** Как иконка выглядит глазами (Screen Recording у ssh
нет), клик и меню (Accessibility нет). Это в «Ждут владельца».

**Реализация.** `crates/molf/src/tray/macos.rs`; живой слой на macOS —
`crates/live/tests/live/macos.rs`, тест `tray`: одно окно слоя 25 больше,
пока помощник жив, и столько же, сколько было, после `"tray": false` и
после `--stop`.
