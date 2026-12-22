# Building Subly

You only need this to change the app. To use it, get the
[finished download](../README.md#download).

## On your Mac

```bash
xcode-select --install          # Apple's compiler
brew install rust cmake
```

Run it from source. It uses the ffmpeg from Homebrew (`brew install ffmpeg`):

```bash
cargo run --release -p subly
```

Work on the interface with a scripted job, without a model, key or video:

```bash
SUBLY_DEMO=1 cargo run -p subly
```

Build the real thing, `dist/Subly.app` and `dist/Subly.dmg`:

```bash
scripts/build-ffmpeg.sh
scripts/bundle-macos.sh
```

## Tests

```bash
cargo test
```

The full run with a real model and a real video is separate, because it needs
both:

```bash
SUBLY_TEST_VIDEO=talk.mp4 cargo test -p subly-core --release --test end_to_end -- --nocapture
```

It prints every line it heard, the speed and the memory used. OpenAI is replaced
by a stand-in unless you also set `SUBLY_TEST_REAL_OPENAI=1`.

## Releases

GitHub builds the app on an Apple silicon Mac for every push. To publish one for
everybody, raise `version` in `Cargo.toml`, then push a tag:

```bash
git tag v3.0.1 && git push origin v3.0.1
```

The download link in the README always points to the newest release.

## Building an OpenAI key into the app

Subly can carry a key, so whoever opens it never sees the key form. Add a
repository secret called `SUBLY_OPENAI_API_KEY` under *Settings › Secrets and
variables › Actions*, then publish a release as above.

**Know what this means first.** This repository and its releases are public.
Anyone can download the app, pull the key out of it in a minute, and spend your
money with it. There is no way to hide a key inside an app. So either

- use a key from a separate OpenAI project with a small monthly budget that you
  can afford to lose, or
- leave it out, which is the default. Each Mac then needs the key once, and it is
  kept in that Mac's Keychain.

A key in the user's own Keychain always wins over a built-in one.
