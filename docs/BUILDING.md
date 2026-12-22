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

Build the real thing, `dist/Subly.app` and `dist/Subly.dmg`. The first time, this
also builds the small ffmpeg that ships inside the app:

```bash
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

Three more scripts check a finished build, and GitHub runs all of them:

```bash
scripts/smoke-test-macos.sh     # installs from the .dmg, starts the app
scripts/update-test-macos.sh    # an old version updates itself to this one
scripts/e2e-macos.sh            # subtitles a clip spoken by the Mac's Japanese voice
```

## Releases

GitHub builds the app on an Apple silicon Mac for every push. To publish one for
everybody, raise `version` in `Cargo.toml`, say what changed in `CHANGELOG.md`
(it becomes the release page), then push a tag:

```bash
git tag v3.1.0 && git push origin v3.1.0
```

*Actions › App › Run workflow* with *publish* ticked does the same without a tag.

The download link in the README always points to the newest release, and every
copy of Subly offers it to its user within a day. The app compares version
numbers, so a release only counts as new if the number went up.

The app isn't registered with Apple, so people have to click *Open Anyway* the
first time. If you join the Apple Developer Program, add these repository secrets
and the next release opens like any other app: `MACOS_CERTIFICATE_P12` (base64),
`MACOS_CERTIFICATE_PASSWORD`, `NOTARY_APPLE_ID`, `NOTARY_TEAM_ID`,
`NOTARY_PASSWORD`.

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
