# Запуск на MacBook

Вся копия проекта находится в `~/workspace/personal/projects/molf`, вместе с
историей Git и отдельными read-only клонами `references/`. Linux build-кэши
не переносятся; GUI собирается для `aarch64-apple-darwin`.

## Обычный запуск

В Finder открыть `research/plugin-system/Launch.command` двойным кликом.
То же из Terminal:

```sh
cd ~/workspace/personal/projects/molf/research/plugin-system
./Launch.command
```

Launcher использует отдельные демонстрационные репозитории, настройки и state в
`/tmp/molf-plugin-demo-<uid>`. Повторный запуск возвращается к тому же daemon.
`Cmd-Q` закрывает GUI; для остановки daemon предназначен `Stop.command`.
Черновики полей пока живут только в памяти GUI, jobs — в памяти daemon.

## Пересборка

```sh
cd ~/workspace/personal/projects/molf/research/plugin-system
nix develop . --command bash scripts/build-macos.sh
```

Нужны Xcode/Command Line Tools и Rust 1.95.0 с target `wasm32-wasip2`.
Скрипт выбирает Apple clang и SDK через `xcrun`, собирает оба WASM-компонента
и нативное окно. По умолчанию два задания Cargo, чтобы сборка умещалась в 16 GB.
Зависимости берутся по Cargo.lock; `MOLF_OFFLINE=1` включает сборку из cache.
Git-aware адрес `.` не затягивает многогигабайтный `target/` в Nix store.

`libghostty-vt.a` находится в `spike/vt-out/lib`. При отсутствии библиотека
собирается Zig 0.16 из `references/ghostty`, без изменений в клоне.
Для первоначальной подготовки библиотека также может быть собрана на Linux
с `-Dtarget=aarch64-macos`; Rust-часть в любом случае собирается на MacBook.

## Отличия от Linux

PTY использует Darwin-сигнатуру `forkpty`. Имя foreground-процесса и его cwd
читаются через `proc_name` и `proc_pidinfo(PROC_PIDVNODEPATHINFO)`, а не `/proc`.
Это нужно, чтобы обычный `cd` менял контекст плагинов без shell integration.
Формат проверен по локальным bindings libc и
[заголовку Apple](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/proc_info.h).

Оконные кнопки и сочетания берутся из существующего macOS keymap.
Linux-сценарий `ui-smoke.sh` использует Xvfb и на macOS не запускается.
Проверки настоящих процессов, Git и Component Model остаются общими.
