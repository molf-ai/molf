# Релизная сборка Android

**Состояние:** к релизу, шаг 2 ([release.md](release.md)) — владелец
2026-10-20. До того было отложено (2026-09-26): на телефон ставился debug
APK через `mobile-live`/adb.

## Зачем

Замерено 2026-09-26: debug APK — 298 МБ, из них 141 МБ —
`libmolf_mobile.so` двух ABI с отладочной информацией (после `strip` —
9,7 МБ на ABI); release-ядро arm64 — 47 МБ, со strip 5,6 МБ; release
APK со strip обеих ABI и без R8 — 39,5 МБ, только arm64 — около 33 МБ.
Память debug на эмуляторе (сценарий `terminal`) — 92–97 МБ PSS, из них
код 42 МБ; графику эмулятор не считает.

Причины в сборке, не в коде:

1. отладочная информация не срезается: `cargo-ndk` 4.1.2 не режет, а
   AGP не может — `ndkVersion` не задан, и он пишет «Unable to strip the
   following libraries», в release тоже;
2. задача `cargoNdk` в `app/build.gradle.kts` всегда собирает
   debug-профиль ядра, и для `assembleRelease`;
3. обе ABI в одном APK — телефону нужна одна `arm64-v8a`, `x86_64`
   нужен эмулятору;
4. `isMinifyEnabled = false` — dex 23–29 МБ; Compose, CameraX и ZXing
   ужимаются R8 сильно.

## Шаги

`ndkVersion` в Gradle; релизный профиль ядра в
release-сборке (`--release` в `cargoNdk` по типу сборки); одна ABI в APK
для телефона, `x86_64` — отдельной сборкой для эмулятора; R8 с правилами
для UniFFI и JNA (рефлексия `Native.register`).

## Открыто

Подпись — вопрос владельцу: свой ключ и APK из GitHub Releases, или
Google Play (подпись Play App Signing, AAB вместо APK, аккаунт $25).

## Проверка

Размер APK и `dumpsys meminfo` на эмуляторе тем же сценарием; цифры выше
— точка отсчёта.
