<div align="center">

# tsuburu

**Find a hitomi.la work by a line you remember.**

A hitomi viewer and downloader: search, read and keep works offline. On a
computer it is one 3.9 MB file, and there are Android and iPhone builds too. No
runtime to install, no index to download. There is a container image too, for anyone who would rather
have one.

[한국어](README.ko.md) · [Releases](../../releases/latest) · MIT

</div>

```console
$ tsuburu
tsuburu is running at http://127.0.0.1:8420/
press ctrl+c to stop
```

- **Find a work by a line you remember** — pages you open are recognised as they arrive
- **Search** hitomi's own index, in Korean or English — nothing is built or synced
- **Read** at full resolution, and **keep** works or single pages for offline
- **Follow artists**, keep favorites, resume where you stopped
- With a published corpus: **1.46M titles offline**, **what a work is about**, and **saying a line in your own words**
- Interface in **한국어 / English / 日本語**

---

<a id="quick-start"></a>

## Quick start

1. **Download** the file for your computer from
   [the latest release](../../releases/latest), unpack it and open it.
   [Which file, and what to open](#install); on a phone or with Docker,
   follow that section instead.
2. **Allow it once.** Windows: *More info*, then *Run anyway*. macOS: try to
   open it, then *System Settings › Privacy & Security › Open Anyway* within
   about an hour. Linux: nothing warns.
   [Step by step, with pictures](#first-run)
3. **Search.** A browser opens at `http://127.0.0.1:8420/`. Confirm you are an
   adult, then type a tag such as `glasses`, or paste a gallery number. To
   search by a line of dialogue, say yes when the search screen offers the
   published dialogue. [More on the first screen](#first-search)

Stuck? See the [FAQ](#faq).

**Contents:** [Install](#install) · [Container](#container) ·
[Requirements](#requirements) · [Storage](#storage) · [Search](#search) ·
[Reader](#reader) · [Updates](#updates) · [Backup](#backup) ·
[Offline](#offline) · [Dialogue search](#dialogue) · [Keywords](#keywords) ·
[Artists](#artists) · [Language](#language) · [Cost](#cost) ·
[Platforms](#platforms) · [FAQ](#faq) · [Build](#build) ·
[When hitomi changes](#troubleshooting) · [Notes](#notes)

<a id="install"></a>

## Install

Nothing is installed. Download, open, and run — the archive holds the program
and a `START-HERE.txt` that says the same thing in two languages.

| Your computer | Download from [the latest release](../../releases/latest) | Then |
| :-- | :-- | :-- |
| Windows | `…windows-msvc.zip` | double-click **tsuburu.exe** |
| Mac, M1 and later | `…aarch64-apple-darwin.zip` | double-click **Start tsuburu.command** |
| Mac, Intel | `…x86_64-apple-darwin.zip` | double-click **Start tsuburu.command** |
| Linux | `…linux-gnu.tar.gz` | run **start.sh** |
| Android | `tsuburu-<version>.apk` | open it on the phone and allow the install |
| iPhone | `tsuburu-<version>-unsigned.ipa` | install it with a sideloading tool (below) |
| Docker | `compose.yaml` | `docker compose pull && docker compose up -d` |

Every release carries `SHA256SUMS`, saying what each of its files should come
to, and `SHA256SUMS.sig`, signing that list with a key that is not on the
account that publishes them. That is what tsuburu checks before it replaces
itself; to check a download by hand, `shasum -a 256 -c SHA256SUMS
--ignore-missing`.

<a id="first-run"></a>

The files are not code signed the way each operating system wants, so each
of them warns once, the first time only:

- **Windows** — a blue *Windows protected your PC* box. Click *More info*,
  then *Run anyway*.

  <img src="docs/images/install-windows-en.gif" width="480" alt="Windows: More info, then Run anyway">
- **macOS 15 and later** — *“Start tsuburu.command” Not Opened*. Click *Done*,
  open *System Settings › Privacy & Security*, scroll to *Security* and click
  *Open Anyway* beside the message about tsuburu, then confirm with your
  password. The button is only there for about an hour after the blocked try;
  if it is gone, double-click the file again first. On macOS 14 and earlier,
  right-click **Start tsuburu.command** and choose *Open* instead. The launcher
  clears the quarantine flag the browser adds, so this happens once.

  <img src="docs/images/install-macos-en.gif" width="480" alt="macOS: Done, then System Settings, Privacy and Security, Open Anyway">
- **Linux** — nothing warns. If your file manager will not run `start.sh`,
  open a terminal in the folder and type `./start.sh`.
- **Android** — the browser may say the file might be harmful; download it
  anyway and open it. Android then asks to allow installs from that browser:
  turn on *Allow from this source*, go back and tap *Install*. Later versions
  are offered in the Settings tab, like everywhere else. Dialogue recognition
  does not run on Android; the published dialogue corpus still searches.

  <img src="docs/images/install-android-en.gif" width="480" alt="Android: download anyway, allow from this source, install">
- **iPhone** — the `.ipa` is not signed, because that needs a paid Apple
  developer account. Install it with a sideloading tool such as AltStore,
  SideStore or Sideloadly and your own Apple ID; with a free Apple ID the app
  has to be signed again every seven days. Dialogue recognition does not run
  on the iPhone either; the published dialogue corpus still searches.

<a id="first-search"></a>

A browser opens at `http://127.0.0.1:8420/`. Confirm you are an adult once and
the search screen appears. The first time, it offers the dialogue of about
108,000 works, published for tsuburu: about 500 MB, fetched once, after which a
remembered line finds works you have never opened. Say *Not now* and it is
still in the Settings tab.

<a id="container"></a>

### Container

`compose.yaml` from the release pulls a built image; put it in an empty
directory and run `docker compose pull && docker compose up -d`, then open
`http://127.0.0.1:8420/` yourself — nothing opens a browser for you. The
image carries tesseract and ffmpeg, which is what dialogue recognition needs
on Linux and what a desktop would otherwise ask you to install.

It listens on the loopback address only. The `ports` line says so, and
changing it lets the rest of your network in — to the whole of hitomi, behind
no password. Open it at `127.0.0.1` or `localhost`, or at this machine's LAN
address once the network is let in; `http://0.0.0.0:8420/` is refused with a
line naming those instead.

An address or `localhost` needs nothing more; a name does. Inside the
container tsuburu listens on `0.0.0.0`, and there it answers to a name only if
it was given that name. If you reach it by one — a reverse proxy that forwards
the name it was reached by, or a local DNS name such as `tsuburu.example.lan`
— list the name in `compose.yaml`, which carries this commented out under the
service:

```yaml
    environment:
      TSUBURU_ALLOW_HOSTS: tsuburu.example.lan
```

Separate more than one with commas, then `docker compose up -d` again;
`docker compose logs` should then show `also answering to the names:
tsuburu.example.lan`. Names are compared without case and without the port,
and an entry that can never be a host, such as one with `https://`, a path or
a `*`, stops the start with an error naming it. A name nobody listed is
refused (403); see the [FAQ](#faq-loopback).

Everything it keeps lives in the `data` volume and survives `docker compose
down`; `down -v` throws that away too. To build from a checkout instead of
pulling, the `compose.yaml` in this repository does that.

The rest of the container is read-only. tsuburu writes to the `data` volume,
mounted at `/data`, and keeps scratch files for page recognition in a 256 MB
`/tmp`; a write anywhere else fails. If you edit `compose.yaml`, keep the
volume at `/data`, and add a mount of your own for anything else that has to
be written.

The same two commands update it. The image follows the newest release and
`pull` is what goes and gets it — `up -d` alone reuses what you already have.
To stay on one release rather than following, put its version in place of
`latest`.

<a id="included"></a>

### Included

Nothing beyond the file you just ran:

| | What you get |
| :-- | :-- |
| **Search** | hitomi's tags, Korean or English. `-term` excludes. |
| **Read** | full resolution, three layouts, either direction, resumes where you stopped |
| **Keep** | a work or a single page, then read it with hitomi unreachable |
| **Remember** | favorites and history, on this machine only, in a file you can move |
| **Dialogue search** | over every work you open — see [below](#dialogue-search) |

<a id="requirements"></a>

### Requirements

Everything above works without anything else. Two kinds of corpus make it
much more capable, and neither is shipped inside tsuburu.

**tsuburu's own dialogue corpus.** The recognised dialogue of about 108,000
works, published as the `corpus` release of this repository. The app fetches
it itself, about 500 MB once: the search screen offers it the first time, and
the Settings tab keeps the button and fetches whatever is published later.
There is nothing to find or import by hand.

**The project-violet corpora.** Two zip files come from
[project-violet](https://github.com/project-violet/violet); its README links
the Google Drive folder that holds them. tsuburu reads what is inside them;
it does not host these files. Download both and unzip them:

- `llm-search-index.zip` (in the `2026-07-17` folder, 2.7 GB) unpacks to an
  `llm-search-index` directory.
- `artifact.zip` (in the `2026-07-11` folder) unpacks to an `artifact`
  directory holding `data.db` and `graph.csv`. Its 3.1 GB `merged-0.fscm` is
  not used and can be deleted. The other zips in the folder are not needed.

| To get | Give it | Size | Import |
| :-- | :-- | --: | :-- |
| project-violet's dialogue index, plus the vectors that let [meaning search](#dialogue-meaning) reach 2.5M passages you have not read | the `llm-search-index` directory | 3.9 GB | `import-artifact <dir>` |
| Titles, artists and characters offline | `artifact/data.db` | 2.2 GB | `import-meta <file>` |
| What a work is about, and works about the same things | `artifact/graph.csv` | 190 MB | `import-keywords <file>` |

Stop tsuburu first (one process opens a database at a time), then open a
terminal in the folder tsuburu was unpacked into and run the command there:
`./tsuburu import-meta ~/Downloads/artifact/data.db` on macOS and Linux,
`tsuburu.exe import-meta …` on Windows. `import-meta` reads `data.db` through
the `sqlite3` command: macOS ships it; on Linux install the `sqlite3`
package, and on Windows put `sqlite3.exe` from sqlite.org on PATH.

The `llm-search-index` directory can instead go through the field under
*Things you almost certainly do not need* › *Import a corpus* in the Settings
tab, while the app is running. That field is shown only where recognition
runs, so on Linux without tesseract use the command. The directory is read
where it sits and never copied, so keep it wherever you like, including an
external disk.

**Searching by meaning** is one more switch in the Settings tab,
*Say it in your own words*: it fetches a 2.3 GB model once. It is there on
computers only. See [Meaning search](#dialogue-meaning).

<a id="storage"></a>

### Storage

| Platform | Path |
| :-- | :-- |
| macOS | `~/Library/Application Support/la.tsuburu.tsuburu/` |
| Linux | `~/.local/share/tsuburu/` |
| Windows | `%APPDATA%\tsuburu\tsuburu\data\` |
| Docker | the `data` volume, at `/data/tsuburu` inside |

Deleting it resets everything and loses only what you imported and read.
Setting `TSUBURU_DATA_DIR` before starting puts it in another folder instead;
to back it up or move it, see the [FAQ](#faq-data).

<a id="search"></a>

## Search

One box asks every source at once — hitomi's tags, your local titles, the
recognised dialogue — and shows each in its own section as it arrives.

They are not merged into one list. A tag intersection and a fuzzy line match
cannot be ranked against each other, and one list would put an arbitrary order
on the answer. Each section links to itself for the full results.

Terms combine with AND; `-term` excludes. A number, or a hitomi address with
one in it, is not searched for: hitomi's index maps words to works, so a
gallery number is an address rather than a term, and pasting one opens that
work.

That matters more than it sounds. hitomi stops listing a work long before it
stops serving it — of a sample of sixty works its index no longer names, **52
still handed over every page**. They are missing from hitomi's own search and
from browsing, but the snapshot still knows them, so the local source finds
them and a number opens them. Where a result is one of those, it says **not
listed on hitomi**: the pages are there now, which is the only time keeping a
copy is still possible.

From the terminal:

```console
tsuburu search "glasses -school"   # search
tsuburu gallery 4170351            # inspect one work
tsuburu serve --port 9000          # pick a port (0 takes a free one)
tsuburu serve --no-open            # do not launch a browser
```

<a id="reader"></a>

## Reader

A work opens on its own page first — cover, title, artists, series, how many
pages, what it is tagged, every page as a thumbnail, and what else is about the
same things — and reading is a step you take from there: **Read**, or **Continue from page 12** if you have been here
before. Leaving the reader comes back to it rather than out of the work. A line
found by dialogue search is the exception: it links to the page it is on.

Three ways to lay a work out. The choice is remembered.

| Layout | |
| :-- | :-- |
| **Scroll** | every page in one column, the way a webtoon is read |
| **Page** | one page, one turn |
| **Spread** | two pages side by side, the cover on its own |

Manga is drawn right to left, so **R → L** flips the arrow keys, the side of the
screen that turns forward, and the order pages sit in a spread. Scrolling and
turning each remember their own fit: filling the width suits a column, fitting
the whole page suits a turn.

| | |
| :-- | :-- |
| **←** **→** | turn, in reading order |
| **Space**, **PageDown** | onward |
| **F** | full screen |
| **Esc** | back |
| Tap the left or right third | turn |
| Tap the middle | clear everything but the pages away, and back again |
| Swipe | turn |
| Pinch, double-click, **Ctrl** + wheel | zoom, then drag to move around; turning the page lets it go |
| Drag a page taller than the frame | move it under the finger |

The slider goes straight to a page, and **▦** — or the page count in the corner,
which is all that is left once everything else has been cleared away — opens
every page at once as thumbnails. They are hitomi's own small copies, about a
thirtieth of the page, and only the ones on screen are fetched: opening the wall
of a 1,537-page work moves around 140 KB.

The next three pages are decoded before you reach them, so a turn is a frame
rather than a wait, and turning a page at a time holds one page in the window
instead of all of them — a 1,537-page work is one image element rather than
1,537.

<a id="phone"></a>

### Phone

The five destinations sit at the bottom, where a thumb reaches them; the filters
keep one row and slide sideways; the controls are sized to be pressed rather
than clicked. The reader takes every touch itself — one finger turns, swipes or
moves a tall page, two pinch — so nothing it does turns into a scroll of the
page behind it. What the help line says changes with the device: a phone is not
told about **Esc**.

<a id="updates"></a>

## Updates

A published copy knows which release it came from, because the workflow that
built it told it — the source names nobody. It asks once when it starts whether
there is a newer one, and if there is, the Settings tab says so. One press
fetches the build for this computer and puts it where the running one is,
moving the old one aside first rather than writing over it; on the platform
that will not delete a running program, the leftover is swept up next time.
Then it says to start tsuburu again.

Nothing is fetched or replaced without being pressed. A copy built from a
checkout has nowhere to ask and offers nothing.

<a id="backup"></a>

## Backup

Favorites, the artists you follow and how far you have read are the only things
tsuburu keeps about you. **Save a copy** in the Settings tab puts all three in
one JSON file (on a phone it is **Send a copy**, handed to the system to keep); **Load a copy** puts them back through the same calls
the interface uses, adding to what is there rather than replacing it. A record
the program will not accept is skipped and counted; the rest still go in. A
file larger than 64 MiB, or holding more than 200,000 records, is far beyond
any library and is not loaded at all: *That file is far larger than any
tsuburu backup*.

<a id="offline"></a>

## Offline

The reader has **Download** and **Download this page**; the Downloads tab shows
what is here and how far each work got.

Pages are stored under the hash hitomi already gives them, so the same page in
two re-uploads is stored once, and deleting a work leaves the pages another one
still needs. Reading a downloaded work never touches the network: the image
proxy answers from disk, and if the metadata cannot be fetched, the page list
on disk is enough to open it.

<a id="dialogue"></a>

## Dialogue search

hitomi's index knows titles and tags. To find a work by a line you remember,
the pages have to be read — recognised by the operating system, and the text
kept. Images are discarded as soon as they are read.

<a id="dialogue-while-reading"></a>

### While reading

**Works you open are read as you go.** Their pages are already coming down to
be displayed, so the image proxy hands what it is carrying to recognition
instead of fetching it again. Nothing extra is downloaded, and a work you have
actually read becomes findable by a line from it.

Pages that already have text are skipped, so re-reading costs nothing. The
Settings tab lists what this collected, with its size, and deletes any of it —
or all of it — on request.

<a id="dialogue-sweep"></a>

### Background sweep

A different thing, and **off by default**: it downloads galleries you have not
opened. Turn it on from the Settings tab and it works while the app is open,
most popular Korean galleries first. Two shortcuts narrow it:

- **Import history** — paste hitomi URLs or ids from your browser history; they
  are indexed before anything else.
- **Hunt** — narrow by tags, language and type, and queue only those.

Passages read on this machine are embedded too when a pack is configured, and
scanned beside the imported index, so this reaches the works you have read.

<a id="dialogue-meaning"></a>

### Meaning search

One switch, *Say it in your own words* on the Settings tab, on computers only:
nobody builds the model server for a phone. Turning it on fetches 2.3 GB once
— the weights from the people who trained them, and a model server from the
people who wrote it — and runs it here. Nothing is fetched before it is
switched on, nothing leaves this computer after, and switching it off stops
the server and keeps the file, so switching it on again is only the time to
read the weights. It comes back on by itself after a restart, because it was
already asked for.

Both halves are checked against the digests they were published with, and
the model server is one pinned llama.cpp build. The first time the switch
comes on after updating from a copy that did not check them, the model server
(11–19 MB) is fetched again. The weights already kept are read through once
to check them, which takes a while, and stay if they match; only weights that
do not match are fetched again.

To use it, open *Filters* under the search box, set *In* to *Dialogue* (listed
once anything is in the dialogue index) and *How to match* to **in my own
words**. That choice is there whether or not the switch is on, but it needs
the switch on to answer. It searches whatever has been read: pages are
embedded as they are recognised, against the model the program is running, so
a corpus somebody else built is an addition rather than a requirement. Write
the line the way you half remember it — wrong words, half the sentence — and
it finds the real one. What it will not do is find a scene from a description
of it: the index holds short lines of dialogue, so a description only lands
near lines that happen to use the same words.

| | |
| :-- | --: |
| Weights | Qwen3-Embedding-4B, Q4_K_M, from Qwen, Apache-2.0 |
| Runs on | llama.cpp's own published build for this computer, one pinned release |
| Fetched | 2.33 GB once, resumed if it is interrupted, kept only if it matches the published digest |
| Kept at | the same place as everything else — deleting it frees the space |

If you would rather run your own — a different quantisation, a GPU box on the
network — there is still an address to point at under *things you almost
certainly do not need*, and a **Check** button beside it: a different model
answers with plausible vectors and useless results, so it embeds a passage
already in the index and compares. Below 0.9 it says so rather than leaving it
to look like a bad corpus. The right model scores 1.000.

<a id="dialogue-corpus"></a>

### Corpus sharing

The text is the expensive part and it is small, so it can travel. The Settings
tab exports what this machine recognised as `.tsd` shards and imports other
people's; files are checked against the hash in their name. A shard larger
than any tsuburu writes is refused, and the message says which limit it
passed.

Text that came from an imported corpus is never included — a shard is your own
reading, and a corpus is the importer's to fetch.

<a id="keywords"></a>

## Keywords

A keyword graph gives the words running through each work, scored by TF-IDF
over its dialogue. A few tens of megabytes against the embedding index's 2.6 GB.

A work shows the words it is about, each a link to everything else those words
run through, and an **About the same things** row under the reader naming what
the two have in common. Coarser than the embeddings — shared words, not shared
meaning — but it costs almost nothing and answers without a model.

Asked from the second volume of a series it answers with the first: they share
four character names. Words held by more than 20,000 works are dropped on
import, and searching for one says so rather than implying it appears nowhere.

<a id="artists"></a>

## Artists

An artist's name in a work links to everything they drew — newest first, with a
count per language so you can stay in the one you read. **Follow** keeps a name
beside your favorites. Needs the metadata snapshot.

<a id="language"></a>

## Language

한국어, English or 日本語. It follows the browser on first run and remembers the
choice; the switch sits at the end of the navigation bar and beside the
reader's header.

Only the wording is translated — titles, tags and dialogue stay in whatever
language hitomi holds them in. Numbers are grouped the way the chosen language
does. An error keeps its English diagnostic, but the sentence above it, the
part that says what to do, is translated.

Adding a language is one file under `web/src/lib/locales/`, typed against the
English one so a missing message is a build error.

<a id="cost"></a>

## Cost

Measured on an M4 Pro (macOS 26.5, 24 GB) over a residential connection, with
all three files imported.

<a id="cost-memory"></a>

### Memory

| What | How much |
| :-- | --: |
| Binary, frontend included | **3.9 MB** |
| Start to first response | **0.4 s** |
| Memory, idle | **22 MB** |
| Memory, searching the dialogue corpus | ~540 MB |
| Memory, with the embedding index open | 2.5 GB (mapped file, reclaimable) |

<a id="cost-disk"></a>

### Disk

| Imported | Size |
| :-- | --: |
| Nothing imported | ~2 MB |
| The model, if the switch is on | 2.4 GB, deleting it turns it off |
| Recognised dialogue, 108,340 works | 1.8 GB |
| Metadata, 1,464,390 works | 1.1 GB |
| Keywords, 106,155 works | 174 MB |
| Embedding index, 2,537,826 passages | 2.6 GB, read in place |

<a id="cost-speed"></a>

### Speed

| Searching hitomi | |
| :-- | --: |
| A term not searched before | **1.6 s** |
| The same search again | **0.7 ms** |
| Two terms intersected | 3.8 s |
| Sorted by popularity | 0.7 s |
| Transferred per search | **5.3 KB** in, 1 KB out |

| Locally | |
| :-- | --: |
| Title, artist, series or character over 1.46M works | **0.19 s** |
| Tag suggestion while typing | 0.8 ms |
| One artist's works with a count per language | 47 ms |
| What a work is about | 1 ms |
| Works about the same things | 2–18 ms |
| Every work a word runs through | 1 ms |

| Dialogue, over 108,340 works | |
| :-- | --: |
| A line you remember, exact | **1.2 s** |
| The same, allowing for misremembering | 0.7 s |
| By meaning, with a pack running | 1.5–3.4 s, nearly all of it the model |

| The reader | |
| :-- | --: |
| Turning to a page already fetched | **12–66 ms**, key to painted |
| Image elements for a 1,537-page work | **1** turning pages, 1,537 scrolling |

| Reading and indexing | |
| :-- | --: |
| Text recognition | **7.4 pages/s** |
| Downloading pages | 1.7 MB/s, 2.5 pages/s |
| Importing a dialogue corpus | 31 s |
| Importing the metadata | 4 min |
| Importing the keyword graph | 25 s |

Most of a hitomi search is latency, not computation: the index is a B-tree six
or seven levels deep and each level is a dependent round trip. tsuburu
prefetches the upper levels at startup, which removes about 70 % of the cost.

<a id="platforms"></a>

## Platforms

Searching, reading, favorites, history, downloads and the published dialogue
corpus work everywhere; the file imports and meaning search need a computer.
Text recognition differs, because tsuburu ships no model and calls whatever
the machine can already reach:

| Platform | Recognition | Decoding |
| :-- | :-- | :-- |
| macOS | Vision | ImageIO |
| Windows | Windows.Media.Ocr | WIC, and tsuburu's own AVIF decoder |
| Linux, other Unix | `tesseract` | `ffmpeg`, ImageMagick or `avifdec` |
| Android, iPhone | none | — |

The first two come with the operating system; Windows cannot read AVIF until
an extension is installed, so tsuburu decodes those pages itself. A decoder has to sit in front of
tesseract because hitomi serves AVIF, which leptonica cannot read. When either
is missing the Settings tab says which one.

Recognition is not equally good everywhere: against Vision's reading of a
Korean page, tesseract found 7 of the 8 words — enough for matching, which
ignores spacing inside Hangul and scores fuzzily, but noisier line by line.

<a id="platforms-scripts"></a>

### Script matching

Titles and dialogue are matched through one encoding covering Hangul, Latin and
everything else, so a Japanese title or a Cyrillic line matches the way a
Korean one does. Spacing is ignored inside Hangul and respected between Latin
words. A work is read in its own language.

<a id="faq"></a>

## FAQ

<a id="faq-open-anyway"></a>

**macOS: there is no *Open Anyway* button.** It is only there for about an
hour after macOS blocked the file. Double-click `Start tsuburu.command` again,
click *Done*, and go straight back to *System Settings › Privacy & Security*.
Right-click › *Open* works on macOS 14 and earlier only.

<a id="faq-avif"></a>

**Windows: do I need the AV1 or AVIF extension?** No. hitomi serves its pages
as AVIF. The browser shows them itself, and for dialogue recognition tsuburu
decodes them with its own decoder rather than asking Windows, which could not
read them without the extension.

<a id="faq-port"></a>

**Port 8420 is already in use.** tsuburu takes another free port and says so
in its window: `port 8420 is not available (…); picking another`, then
`tsuburu is running at http://127.0.0.1:<port>/`, and the browser opens there.
If what holds it is another tsuburu using the same data folder, it says
`tsuburu is already running.` and stops instead: use the one that is open, or
stop it first. To choose a port yourself, `tsuburu serve --port 9000` (`0`
takes any free one).

<a id="faq-loopback"></a>

**The browser shows *this server answers only to this machine's own loopback
address or localhost*.** By default tsuburu listens on this machine only, and
`--host localhost` does the same. It then answers only to `127.0.0.1`,
`[::1]` or `localhost`; a port forwarded to it and opened under this
machine's LAN address or any other name or address is refused. Open
`http://127.0.0.1:8420/`, or the address it printed, on this machine. To open
it from another device, start it with `tsuburu serve --host 0.0.0.0`, as the
[container](#container) does. It then prints `anything that can reach this
machine can open it`, and that is so: the rest of your network gets the whole
of hitomi, behind no password. Bound that way, `http://0.0.0.0:8420/` itself
is refused with a line naming what to open instead: `localhost` on this
machine, or `127.0.0.1` or the LAN address.

Bound to the network, it answers to any IP address and `localhost`, but a name
gets a different line: *refused the name <name>: this server answers to an IP
address or localhost, and to a name only if it was started with --allow-host
<name> or with the name in TSUBURU_ALLOW_HOSTS (comma-separated)*. The name
after *refused the name* is the one the request carried, so behind a proxy it
is the one to list. Open it by its address instead, or list the name:
`tsuburu serve --host 0.0.0.0 --allow-host tsuburu.example.lan`, with
`--allow-host` repeated or the names comma-separated for more, or the names
comma-separated in `TSUBURU_ALLOW_HOSTS`, which is how the
[container](#container) takes them. At the start a network bind prints which
names it answers to: `also answering to the names: tsuburu.example.lan`, or
`answering to IP addresses and localhost; add a name with --allow-host <name>
or TSUBURU_ALLOW_HOSTS` when none was given. Listing a name does not open the default
loopback mode: there tsuburu prints `--allow-host and TSUBURU_ALLOW_HOSTS
change nothing on loopback; ignoring them` and still refuses every name but
`localhost`.

<a id="faq-api"></a>

**An `/api/...` address says *this only takes requests from its own pages*.**
The API answers tsuburu's own pages, so an `/api/...` address typed into the
address bar or opened from a bookmark is refused (403). The pages themselves
open as before, from anywhere, and an image opened in a tab of its own still
shows.

<a id="faq-update"></a>

**The update says it could not be fetched.** The message after the colon says
why. *could not put it in place* means tsuburu could not write beside itself:
it unpacks the new build into a `.tsuburu-update` folder next to the running
program and moves the old one aside, so that folder has to be one you can
write to. Move the whole tsuburu folder somewhere you own, such as your home
folder, start it from there and press the button again, or fetch the new
release by hand and replace the folder; your data is kept elsewhere.

*arrived too slowly* or *took too long* means the connection stalled; try
again on a steadier one.

*is not what the release says it is*, *not signed by whoever publishes
tsuburu*, *not where it is published*, *not the one for version …*, *is not
newer than this copy* and *larger than any release file should be* mean the
download was refused on purpose: what arrived is not what was published. Do
not install that release by hand, because a hand download is the same
files. Try again later; to check a download yourself, run
`shasum -a 256 -c SHA256SUMS --ignore-missing` in its folder. In the
container, update with `docker compose pull && docker compose up -d`.

<a id="faq-dialogue"></a>

**Dialogue search finds nothing.** It only knows what has been read. On a
computer, pages are recognised as you open them; beyond that, fetch the
published dialogue (offered on the search screen once, and in the Settings tab
any time) or [import a corpus](#requirements).

<a id="faq-meaning"></a>

**There is no "in my own words".** It is under *Filters* below the search box,
as *How to match*, and only while *In* is set to *Dialogue*. *Dialogue* is
listed once anything is in the dialogue index: pages read here, or the
published dialogue. To answer, it needs *Say it in your own words* turned on
in the Settings tab, which fetches a 2.3 GB model the first time. Phones do
not have that switch. See [Meaning search](#dialogue-meaning).

<a id="faq-phone"></a>

**Android and iPhone do not recognise pages.** There is no recognition on
phones, so reading a work does not make it searchable by dialogue there. The
published dialogue corpus still searches by its words; fetch it from the
search screen or the Settings tab. Meaning search is not available on phones
either.

<a id="faq-iphone"></a>

**The iPhone app stopped opening after a week.** An app signed with a free
Apple ID lasts seven days. Sign it again with the same tool you installed it
with; a paid developer account lasts a year.

<a id="faq-data"></a>

**Where is my data, and how do I back it up or move it?** In the folder under
[Storage](#storage). For favorites, followed artists and reading progress,
**Save a copy** in the Settings tab and **Load a copy** on the other machine
([Backup](#backup)). For everything else (downloads, recognised dialogue,
imports, the model), stop tsuburu and copy the whole folder: put it in the same
place on the other machine, or start tsuburu there with `TSUBURU_DATA_DIR` set
to it. An imported `llm-search-index` directory is not inside that folder; it
is read from where it was imported, so keep it at the same path or import it
again. The dialogue you recognised yourself can also travel as `.tsd` shards
([Corpus sharing](#dialogue-corpus)).

<a id="build"></a>

## Build

Rust 1.90+, Node 20+.

```console
cd web && npm install && npm run build && cd ..
cargo build --release
```

The frontend is embedded at compile time, so the release is a single file.
`web/dist` is not committed; a build that skips the frontend still compiles and
then says the assets are missing.

```console
cargo test --workspace                     # offline, against recorded bytes
cargo test -p tsuburu-fetch -- --ignored   # hits the live site
```

The offline suite parses real captured bytes, so it verifies the actual format
rather than an idealised one. The live suite is what tells you the site changed.

<a id="troubleshooting"></a>

## Troubleshooting

This is about hitomi changing under tsuburu. For trouble running tsuburu
itself, see the [FAQ](#faq).

Sooner or later it will break: hitomi's index format is undocumented and its
domain has already moved once. tsuburu checks what it reads and, when the
format is not what it expects, says the site has changed and an update is
needed — rather than showing wrong results or an empty screen.

All knowledge of hitomi's formats lives in `tsuburu-hitomi`. That is the only
place a fix has to go.

<a id="notes"></a>

## Notes

tsuburu runs entirely on your own machine. It does not host or redistribute
content; it relays only the requests you make, and limits how many at once. The
site it searches contains adult material and the application is for adults.

Stopping with Ctrl-C or a TERM closes the databases. Killing it outright leaves
them to be repaired on the next start — on a full corpus, half a minute.

<a id="layout"></a>

## Repository layout

```
crates/tsuburu-hitomi     hitomi's formats: index, search, metadata, image URLs
crates/tsuburu-fetch      HTTP client, range requests, node cache
crates/tsuburu-server     JSON API, image proxy, background indexer
crates/tsuburu-store      favorites, history, followed artists
crates/tsuburu-korean     Korean search-term dictionary
crates/tsuburu-ocr        recognition behind a trait: Vision, WinRT, tesseract
crates/tsuburu-dialogue   recognised text, matching, shards, corpus import
crates/tsuburu-meta       local metadata snapshot and its search
crates/tsuburu-embed      nearest-neighbour search over an embedding index
crates/tsuburu-downloads  pages kept on disk, shared by content hash
crates/tsuburu-keywords   what each work is about
crates/tsuburu-text       multi-script matching shared by the stores
crates/tsuburu            CLI and server entry point
web/                      Svelte 5 + Vite frontend
docs/superpowers/         design specs and implementation plans
```
