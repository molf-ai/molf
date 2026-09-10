# Замеры

Дата: 2026-09-10. Машина: AMD Ryzen 9 7900X, 24 логических CPU, NixOS,
Linux 7.2.2, rustc 1.95.0 (`59807616e`). Окружение — собственный `flake.lock`.

Числа из `plugin-api/lifecycle-spike` не переносятся сюда: там другой host и нет GUI.

## Backend, первый полный прогон

Команда из корня репозитория:

```sh
nix develop path:./research/plugin-system --command cargo test --offline --release \
  --manifest-path research/plugin-system/spike/Cargo.toml \
  -p molf-plugin-runtime -j 4 -- --nocapture
```

4 теста прошли за 3,12 s; тесты выполнялись параллельно. Из этого прогона:

| Измерение | Значение | Что именно измерялось |
|---|---:|---|
| Принятие коммита | 0,047 ms | Один вызов host API + WASM dispatch, без транспорта/GUI; hook длится 2 s |
| Отмена процесса с группой | 5,071 ms | От запроса отмены до terminal state, один образец |
| Проверка другого view во время commit | < 200 ms | Только порог assertion, не распределение задержек |
| История stdout/stderr при flood | < 65 700 B на файл | Оба потока дочитаны; terminal state `output capped` |

Это функциональные smoke-замеры, **не p50/p99 и не оценка производительности
готового приложения**. Повторить тест можно командой выше; сырые числа печатаются
самим тестом. Значения fuel/очередей не калибровались на целевую нагрузку.

## Транспорт и native UI

`scripts/ui-smoke.sh` запускает Xvfb 2480×980, два окна по 1220×940 и отдельные
runtime/config/state/repositories в `/tmp/molf-plugin-ui.*`. После запуска
`lab-probe` говорит с тем же daemon сначала MessagePack, потом JSON.
Он создаёт job, открывает его через session facade и проверяет текст на настоящем
экране Ghostty/PTY. Затем закрывает view, открывает новую и отменяет прежний job.
Результат: [transport.txt](evidence/transport.txt).

Ручной проход синтетическим вводом X11 в этих тестовых окнах:

* [Два разных root и четыре view](evidence/01-two-windows.png).
* [Параллельные Slow check / Check и падающий рецепт другого root](evidence/03-running.png).
* [Успешный commit и сохранённый следующий черновик](evidence/04-draft-after-commit.png).

Последний проверялся не только по снимку: `git log -1 --format=%s` в Aurora
вернул `Commit from Aurora`. Основной репозиторий molf в этих действиях не участвовал.

Gate каталогов: `cargo test --release -p molf-window --test catalogue` — 1 passed;
ключи также проверяются `i18n-embed-fl` при сборке.

## Финальный проход

Повторный backend-прогон после доработок: 4 passed, 3,12 s; принятие commit
0,041 ms, отмена 5,070 ms. Эти отдельные образцы не объединяются в статистику.
После rustfmt старый строковый scanner catalogue gate перестал замечать
многострочный `t!`; scanner исправлен, повторный gate — 1 passed.

Полный native-сценарий теперь записан в `scripts/ui-smoke.sh`:

```sh
nix develop path:./research/plugin-system --command bash research/plugin-system/scripts/ui-smoke.sh
```

Он создаёт чистые fixtures, выполняет действия через кнопки и поле ввода,
проверяет git history и количество окон. Снимки дополнительно просмотрены:

| Сценарий | Наблюдение |
|---|---|
| [Open live log](evidence/05-live-terminal.png) | В окне Aurora появился второй терминал с `Recipe: slow`, правильным root и живыми строками |
| [Crash](evidence/06-crash.png) | Оба Runbook остановлены; Git работает; Reload остаётся виден |
| [Reload](evidence/07-reloaded.png) | В обоих Runbook runtime generation 2; job #13 продолжает вывод |
| [Перед закрытием GUI](evidence/08-before-close.png) | Job #14 running, исходный view 2; терминал показывает job #13 |
| [После повторного открытия GUI](evidence/09-reopened.png) | Два окна восстановлены; новый view 8; прежний job #14 running, прогресс увеличился |

При этом новое окно закономерно не восстановило `Next Aurora draft`: черновик
пока живёт в памяти панели. Это видимый предел прототипа, а не обещание сохранения
пользовательского ввода при рестарте GUI. История jobs и PTY пережили закрытие.

Снимки и transport.txt последнего прогона относятся к
`/tmp/molf-plugin-ui.mdlHQH`. Тестовый GUI, Xvfb и daemon после проверки остановлены.

## macOS, 2026-09-10

Машина: Apple M1, 8 CPU, 16 GiB RAM; macOS 26.5 (Darwin 25.5.0), Apple SDK
26.2, Rust 1.95.0, Zig 0.16.0. Те же Cargo.lock и версии GPUI/Wasmtime.
Нативный бинарник проверен через `file`: `Mach-O 64-bit executable arm64`.

Первая Cargo release-сборка GUI и client, `-j 2`, заняла 12 min 55 s, включая
загрузку Cargo-зависимостей. Установка toolchain, получение Nix-окружения и
предварительная сборка Ghostty в это время не входят. Это один запуск,
не сравнительный benchmark. Повторить сборку — по [инструкции MacBook](macos.md).

После подготовки окружения и WASM-компонентов:

```sh
cd ~/workspace/personal/projects/molf/research/plugin-system
GHOSTTY_VT_LIB_DIR="$PWD/spike/vt-out/lib" cargo test --locked --release \
  --manifest-path spike/Cargo.toml -p molf-session -p molf-plugin-runtime -j 2 -- --nocapture
```

[Финальный вывод](evidence/macos-tests.txt): 4 backend-теста прошли за 3,69 s,
6 PTY-тестов — за 1,01 s. Первый прогон нашёл две непереносимые предпосылки
тестовых fixtures; исправления и причина записаны в [журнале](log.md).

Запуск и повторное открытие:

```sh
MOLF_LAB_DEMO=/tmp/molf-macos-smoke-501 MOLF_QUIT_MS=8000 ./Launch.command
spike/target/release/lab-probe \
  /private/tmp/molf-macos-smoke-501/runtime/molf-plugin-lab/daemon.sock \
  /private/tmp/molf-macos-smoke-501/repos/aurora
MOLF_LAB_DEMO=/tmp/molf-macos-smoke-501 MOLF_QUIT_MS=5000 ./Launch.command
MOLF_LAB_DEMO=/tmp/molf-macos-smoke-501 ./Stop.command
```

Оба процесса GUI завершились с кодом 0. В `state/state.json` после повторного
открытия ровно два окна; у каждого построен dock с Terminal, Git и Runbook;
две shell sessions остались при своих канонических root. `lab-probe` вернул
PASS для MessagePack/JSON, typed reveal, настоящего PTY-вывода, captured root,
закрытия/открытия view и явной отмены. `Stop.command` остановил daemon.
Полный визуальный проход с вводом и снимками по-прежнему относится к Linux/Xvfb;
этот macOS-прогон проверяет сборку, запуск, восстановление и backend.
