# Журнал

## 2026-09-23

**Документация.** `ai.google.dev/gemini-api/docs/transcribe` и карточка
модели: `gemini-3.5-transcribe` — файлы до часа, `gemini-3.5-transcribe-live`
— поток через Live API (WebSocket, до 10 минут сессии). Конфигурация:
`generation_config.transcription_config` с `mode` (`"smart"` или
`{"type": "verbatim"}`), `language_codes` (BCP-47), `custom_vocabulary` (до
1000 слов, рекомендуют ≤100), `diarization_mode`, `timestamp_granularities`.
Словарь несовместим с диаризацией и таймстемпами; `smart` — тоже. Для
диктовки нужны только `mode`, `language_codes`, `custom_vocabulary`. Цена:
$0.003/мин звука + $0.002/мин текста; бесплатный tier есть.

**Запись.** На машине владельца PipeWire; `pw-record --raw --rate 16000
--channels 1 --format s16 -` пишет сырой PCM в stdout и корректно
завершается по SIGTERM. Микрофон по умолчанию (Audient iD14 Mic1) был
**выключен** (`wpctl`: `[MUTED]`) — обе пробные записи дали нули. Владельца
не было рядом, включать микрофон без него не стал; цепочка проверена на
публичном сэмпле (Harvard sentences, OSR, 8 кГц) и на записанной тишине.

**Запрос.** Inline `{"type":"audio","data":<base64>,"mime_type":"audio/wav"}`
принимается без загрузки через Files API (лимит 20 МБ на запрос — ~10 минут
при 16 кГц s16 mono). `audio/l16` без параметров отвергается («Rate and
channels are required»), с параметрами не проверял: WAV проще.

**Ответ.** `output_text` в REST-ответе отсутствует (это поле SDK); текст —
`steps[type=model_output].content[type=text].text`. Ошибки в двух формах:
`{"error":{"code":400,"message":…,"status":"INVALID_ARGUMENT"}}`, у плохого
ключа — обёрнуто в массив; `{"error":{"message":…,"code":"not_found"}}` у
неизвестной модели. Разбор: взять `error.message` откуда бы то ни было,
иначе — HTTP-статус и начало тела.

**Поведение модели.** Тишина 6 с → `''`. Клип, обрезанный на середине
предложения: `smart` — «The birch canoe slid on the smooth planks.» (хвост
«Glue the sheet» выброшен), `verbatim` — «…Glue the sheet». Неверная
подсказка языка (`ru-RU` на английской речи) не ломает: распознано
по-английски. Кириллица в `custom_vocabulary` принята.

**Латентность.** 3.2–4.2 с на запрос при 5 и 30 с звука — накладные, не
длина. Для диктовки терпимо; ниже секунды даст только live-вариант, это
отдельный шаг.

**Шорткат.** Что принято: VS Code — `ctrl-alt-v` (удержание — push-to-talk,
нажатие — переключатель); Windows — `win-h`; macOS — двойной `fn`;
Claude Code — удержание пробела в своём поле; сторонние диктовщики —
`ctrl-space`, `ctrl-shift-space`. В molf зона приложения на Linux —
`ctrl-shift-*` (C8), `ctrl-shift-space` занят переключателем сессий; первый
вариант был `ctrl-shift-m` (mic). Владелец попросил без шифта. Пересчёт
занятости `ctrl+буква` (архив research/keymap: readline 23 из 26, vim 26;
Claude Code — ctrl-a/b/c/d/e/g/j/k/l/n/o/p/r/s/t/u/v/w/y/z, Codex —
ctrl-c/d/g/l/u): свободных нет, дешевле всех `ctrl-q` — tty глотает его как
XON при `ixon` (по умолчанию и в zsh), программы его не видят. Итог —
`ctrl-q` на обеих платформах. Переключатель, не удержание:
биндинги GPUI срабатывают на нажатие, отпускание клавиши до действия не
доходит; push-to-talk потребует `on_key_up` в терминале — оставлено.
