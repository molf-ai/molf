# Запуск и сценарии

Для MacBook — [запуск двойным кликом и пересборка](macos.md).

Из `research/plugin-system`:

```sh
nix develop path:. --command bash scripts/build.sh
nix develop path:. --command bash scripts/demo.sh
```

Для сборки нужен установленный target `wasm32-wasip2`. Скрипт использует Cargo.lock
и Cargo cache; `MOLF_OFFLINE=1` запрещает загрузку зависимостей.
Ghostty берётся из своего `spike/vt-out/lib` или уже собранного
`research/terminal-engine/spike/vt-out/lib`, как в исходном remote spike.

Демка печатает свой temp-каталог и команду повторного открытия. Настройки, state,
socket, git-конфигурация и файлы находятся отдельно от рабочего проекта.
Открываются два настоящих окна: Aurora и Borealis. Справа Git plugin, снизу
Runbook plugin, в центре — терминал. Панели можно перемещать средствами dock.

1. В Aurora нажать **Slow check**, затем **Check**. Оба job видны одновременно.
   В Borealis запустить **Failing build**. Ошибка появляется только в его контексте.
2. У работающего job нажать **Open live log**. Откроется настоящая PTY-сессия
   просмотра журнала в том же окне. При переключении на неё root остаётся прежним.
3. Закрыть окно Aurora и снова открыть демку с напечатанным `MOLF_LAB_DEMO`.
   В Runbook того же root виден job с прежним номером и актуальным состоянием.
4. Нажать **Cancel** у Slow check. Дочерний shell и обычные потомки его process
   group завершаются; статус остаётся в истории.
5. В Git Aurora нажать **Stage all**, написать сообщение и нажать **Commit**.
   Hook держит коммит две секунды. За это время написать следующий черновик:
   успешный старый коммит не должен его очистить.
6. Повторить с переключением root: создать терминал второго репозитория в этом
   окне или выполнить `cd` в shell и дождаться обновления cwd. Новый root должен
   получить свой черновик, а коммит выполниться в исходном. Возврат к root
   восстанавливает его локальный текст, пока жива панель.
7. Нажать **Output flood**. Оба потока заполнят capture, но процесс завершится.
   Видны статус ограничения, последние строки и ограниченный журнал.
8. Во время проверки нажать **Crash plugin** в Runbook. Этот plugin остановится
   во всех его views; Git останется рабочим. **Reload plugin** создаст новый
   runtime, покажет host jobs и не запустит старую проверку повторно.

Проверки backend:

```sh
nix develop path:. --command cargo test --locked --offline --release \
  --manifest-path spike/Cargo.toml -p molf-plugin-runtime -- --nocapture
nix develop path:. --command cargo test --locked --offline --release \
  --manifest-path spike/Cargo.toml -p molf-window --test catalogue
```

Отдельные jobs переживают окна и Reload guest. Restart daemon не покрыт:
после остановки daemon история этого запуска теряется.

Полный проход GUI на виртуальном дисплее:

```sh
nix develop path:. --command bash scripts/ui-smoke.sh
```

Сценарий сам создаёт репозитории, открывает окна, нажимает кнопки, набирает
сообщение и перезапускает GUI. Он проверяет git history и количество окон;
состояние поля, расположение панелей и прогресс до/после закрытия проверяются
по PNG в `evidence/`. В конце тестовый daemon и Xvfb останавливаются.
