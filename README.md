# Subly

**Drop in a Japanese video. Get English subtitles.**

Subly is a Mac app. It listens to the video on your own Mac, translates what it
hears into natural English, and saves a subtitle file next to the video that
players like VLC and IINA pick up by themselves.

![A sample job: chunk 5 is being listened to while the finished chunks are already in English](docs/images/job.png)

## Download

### [⬇ Download Subly for Mac](https://github.com/Udit8158/subly/releases/latest/download/Subly.dmg)

You need a Mac with an Apple chip (M1 or newer) and macOS 13 or later.

1. Open **Subly.dmg** and drag **Subly** onto **Applications**.
2. Open Subly. The first time, macOS says it can't verify the app, because it
   isn't registered with Apple (that costs $99 a year). To allow it, open
   **System Settings › Privacy & Security**, scroll down and click
   **Open Anyway**. You only do this once.

<details>
<summary>macOS says the app is damaged, or there is no Open Anyway button</summary>

Open the Terminal app, paste this and press Return:

```bash
xattr -cr /Applications/Subly.app
```

</details>

There is nothing else to install. On first launch Subly checks your Mac,
suggests a speech model, downloads it, and shows you when everything is ready.

## Use it

1. Drop a video, several videos, or a whole folder on the window.
2. If you like, say what it's about. Names and the topic help accuracy a lot.
3. Press **Make subtitles** and watch it work.

Long videos are cut into chunks at quiet moments. You see each chunk being heard
and translated, and can click any of them to read its lines. Press **Pause** or
quit whenever you want: finished chunks are kept, and it carries on from there.

Press **⌘+** and **⌘−** to make everything larger or smaller.

## Updates

When there is a new version, an **Update** button appears at the bottom left.
Click it and Subly downloads the new version, replaces itself and opens again.
It never interrupts a video. Version 3.0.0 doesn't have the button yet, so
download the next one from here once.

## Choosing a speech model

| Model | Download | Pick it when |
|---|---|---|
| **Turbo** (recommended) | 0.6 GB | Almost always. In our Japanese test it was as accurate as Large, faster, and used under half the memory. |
| **Large** | 1.1 GB | Turbo mishears a video and you want a second opinion. |
| **Medium** | 0.5 GB | You prefer the older mid-size model. Turbo is usually better. |
| **Small** | 0.2 GB | A rough draft, or very little free space. |

## Privacy and cost

- **The video and its sound never leave your Mac.** Only the Japanese text is
  sent to OpenAI to be translated.
- **Once a day Subly asks GitHub** whether there is a newer version. It sends
  nothing about you or your videos.
- **Translation costs a few cents.** Roughly 25¢ per hour of talking with *Best*
  and 2¢ with *Budget*. The app shows the running total.
- **Your OpenAI key lives in the macOS Keychain.** If you used an earlier version
  of Subly, the key you saved then is found automatically. Otherwise you paste
  one [from here](https://platform.openai.com/api-keys) once.

## More

- [How it works](docs/HOW_IT_WORKS.md), in plain words
- [Building it yourself](docs/BUILDING.md), releases, and building a key into the app
- [Codebase course](https://sublyapp.vercel.app/course), about the older Python
  version (v2)
