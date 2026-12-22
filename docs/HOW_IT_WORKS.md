# How Subly works

One video goes through five steps. You can watch each of them in the app.

```
 video
   │
   ▼
 1 Read audio      loudness of every moment → the waveform you see
   │
   ▼
 2 Split           cut into chunks, always at a quiet moment
   │
   ▼
 3 Listen          find the talking → Whisper writes down the Japanese   ┐ chunk
   │                                                                    │ after
   ▼                                                                    │ chunk
 4 Translate       OpenAI turns it into English                          ┘
   │
   ▼
 5 Save            video.en.srt, next to the video
```

## 1. Read audio

Subly reads just the sound out of the video, using a small copy of ffmpeg that
ships inside the app. If the video has several audio tracks, it picks the
Japanese one. Nothing is written to your disk.

## 2. Split into chunks

A long video is divided into chunks of 2 to 8 minutes. Subly looks around each
ideal cutting point for the quietest moment, so a cut never lands in the middle
of a word.

Chunks are what keep memory use flat. At most three chunks of sound are in memory
at any time, whether the video is ten minutes or five hours long.

## 3. Listen in Japanese

Two models work together, both on your Mac:

- **A voice detector** (Silero, under 1 MB, built in) marks where someone is
  talking. Everything else is skipped.
- **Whisper** (the model you chose) runs on your Mac's graphics chip and writes
  down what is said.

Whisper always processes 30 seconds at a time, even if only two of them contain
speech, and it tends to make things up when it is given silence. So Subly lays
the stretches of speech side by side, fills those 30 seconds with nothing but
talking, and moves the times back afterwards. That is both faster and more
accurate.

Quiet passages are turned up first. Otherwise someone whispering right after an
argument would be missed.

Then a clean-up removes what Whisper still invents: stock phrases such as
"thanks for watching", the same line over and over, and long drawn-out sounds.

## 4. Translate to English

The lines go to OpenAI in batches of up to 40. Each batch also contains your
notes, the last few translated lines and the next few Japanese ones, so names
stay the same and half sentences make sense. Every line has a number that has to
come back, so a translation can't end up at the wrong moment.

## 5. Save

Long stretches are divided where a sentence ends. Lines stay on screen long
enough to read, never overlap, and wide ones are broken in two. The file is named
after the video. If a file with that name is there already and you have edited
it, yours is left alone and the new one gets a number.

## What makes it fast

- **Three things happen at once.** While the graphics chip listens to chunk 5,
  the processor prepares chunk 6 and OpenAI translates chunk 4.
- **Silence is never processed.**
- **Compact models.** The speech models are stored in a compressed form, about a
  third of their original size on disk and in memory.
- **Nothing is done twice.** Every chunk is saved when it is finished. Pause,
  quit, or switch the translator, and only what is missing gets done.

## Where things are

| What | Where |
|---|---|
| Speech models, settings | `~/Library/Application Support/Subly` |
| Finished chunks (text only, removed after two months) | `~/Library/Caches/Subly` |
| OpenAI key | Keychain Access, entry `subly` |

## The code

```
crates/core    the engine: no windows, no buttons, fully tested
  audio.rs       reading sound through ffmpeg
  plan.rs        where to cut
  speech.rs      finding speech, packing it into windows
  listen.rs      Whisper
  clean.rs       removing invented text
  translate.rs   OpenAI
  srt.rs         writing subtitles
  cache.rs       remembering finished work
  pipeline.rs    runs all of the above side by side
  job.rs         turns events into the state the app draws
  update.rs      replacing the app with a newer version
crates/app     the window, written with Dioxus
```

The engine reports events ("chunk 3 was heard, here are its lines"). `job.rs`
folds them into one picture of the job, and the app draws that picture. That is
the only connection between the two.
