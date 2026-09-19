# Решения реализации

Формат записи: что решено, почему, что отпало, на чём держится.

## I1 — Окружение: корневой `flake.nix`, Rust из rustup по `rust-toolchain.toml`

2026-09-19

**Решено.** Корневой `flake.nix` — объединение окружений спайков
(`research/remote/flake.nix`): zig 0.16, системные библиотеки GPUI, Xvfb,
dbus/AT-SPI, xdotool, imagemagick. `flake.lock` перенесён из `research/remote`,
чтобы nixpkgs остался тем же, на котором спайки собирались и мерились. Rust
берётся из rustup по пину `rust-toolchain.toml` (1.95.0), а не из nixpkgs.

**Почему.** A14 требует flake в корне. Rust из rustup — так собирались все
спайки; замена на toolchain из nixpkgs поменяла бы компилятор под уже
закреплённым `Cargo.lock` GPUI без причины.

**Отличие от окружения спайка.** `RUST_BACKTRACE=1` из env убран: A16 прямо
запрещает его по умолчанию (×16 к цене ошибки в горячем пути).

## I2 — Перенос спайков: `research/remote/spike` как основа, сессия — из `plugin-system`

2026-09-19

**Решено.** Крейты `proto`, `daemon`, `client`, `model`, `settings`, `keymap`,
`window`, `hook`, `ghostty-vt` скопированы из `research/remote/spike/crates`;
`session` — из `research/plugin-system/spike/crates/session`, потому что только
там есть порт на Darwin (A17: сигнатура `forkpty`, `proc_pidinfo`). Остальное
в `plugin-system` — копия `remote` плюс плагинный хост, который в v1 не идёт.
`Cargo.lock` перенесён из `research/remote/spike`: он держит коммит GPUI
`f66ed399` (A10).

**Что изменено при переносе.** Каталог рантайма `molf-remote` → `molf` (DM,
таблица «что берём»); отдельные бинарники `molfd` и CLI-`molf` убраны — один
исполняемый файл с тремя ролями (A1); каталог строк переименован в
`molf.ftl` — имя файла обязано совпадать с именем крейта (L1).

## I3 — Дерево Ghostty: скрипт с пином, урезанное дерево, кеш Zig в `target/`

2026-09-19

**Решено.** `vendor/fetch-ghostty.sh` кладёт в `vendor/ghostty/` дерево Ghostty
на закреплённом коммите `76e568b` без `.git`, `macos/`, `images/`, `test/`,
`po/`, `example/`, `dist/`, `.github/` — только корневые каталоги с этими
именами: вложенные `test/` внутри `zig-pkg/` импортируются build-скриптами, и
без них `zig build` падает на `translate_c` (найдено первой же сборкой).
`build.rs` крейта `ghostty-vt` запускает `zig build -Demit-lib-vt=true
-Doptimize=ReleaseFast`; кеш Zig (≈410 МБ) лежит один раз в `target/zig-cache`,
а не в `OUT_DIR` каждого профиля. `GHOSTTY_VT_LIB_DIR` подставляет готовую
библиотеку и пропускает Zig — для пакетирования и CI.

**Почему.** A11 закрепляет сборку из `build.rs` и пин коммитом. Вырезанные
каталоги на `lib-vt` не влияют и весят ≈45 МБ. Само дерево в git пока не
лежит — это отхождение X1, решение за владельцем.
