# Credential presence tests

Run from the Yoink repository root:

```sh
node --test frontend/products/insight/tests/credentials.test.mjs
```

The tests use Node's TypeScript stripping API and a recording transport. They check editor wiring without backend or provider requests. Translations live in `frontend/src/locales/en.json` and `frontend/src/locales/ru.json`.

Run `just verify-fe` for integrated TypeScript checks. Browser interactions and native responses require the process fixture.
