# sdkspike: форма SDK на настоящем компиляторе

Три вопроса из `README.md` исследования, п. 0, которых без компилятора не
выяснить: замыкания `then` с `this: &mut Self` при `'static`, снятие частей,
которых нет в снимке, и дерайв `Act`/`Tag`/`Part` через строку контракта.

Что лежит: `wit/` минимальный контракт (ящик `wait`/`wait-for`, `run`,
таймеры, публикация частей), `molf/` скелет SDK с циклом, `molf-macros/`
атрибут `#[plugin]` и три дерайва, `plugin/` гит-панель в форме `sdk.md`,
`host/` синхронный wasmtime 48, который гонит сценарий из 51 проверки.

```sh
cargo build -p plugin --target wasm32-wasip2 --release
cargo build -p host --release
./target/release/host target/wasm32-wasip2/release/plugin.wasm
```

Итог: 51 проверка, 0 провалов, гость 170 КБ. Что установлено, в
`../../measurements.md` §10 и `../../sdk.md`, «Уточнения после спайка».
