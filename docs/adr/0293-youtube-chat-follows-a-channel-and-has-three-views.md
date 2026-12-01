<!-- @doc
id = "ADR-0293"
title = "The YouTube chat source follows a channel and has three views"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0293: The YouTube chat source follows a channel and has three views

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0051](0051-youtube-without-a-required-oauth-client.md) §1, kept by
[ADR-0058](0058-youtube-sign-in-with-a-jstream-client.md), made the "YouTube chat"
source a browser-source preset on YouTube's public popout chat page, with no sign-in.
It planned the source's main setting as the user's channel, set up once, with the
source finding the channel's current live video on its public live page. The source as
built takes only a video: each broadcast has a new video ID, so the setting must be
changed every stream.

Streamers who show chat with a separate overlay tool use three views of it: the chat
log, only the latest message, and a wall that the chat's emoji float up. All three can
be drawn from the popout chat page, which holds every message as it arrives, but only
by code running in that page: CSS alone can't pick out the newest message of several
kinds, or turn emoji into an animation. A page's custom CSS is the only thing JStream
puts into a page today.

<a id="decision"></a>
## Decision
**1. A kind built on a browser source can give its page a built-in script.**
`PageSpec` gains `script`: JavaScript the helper runs in the main frame after the
custom CSS, on every load, at most 32 KiB, empty for none. It is JStream's own code,
compiled in: no setting, protocol call or page can set it, so a page still runs no
script but its own and this one. The plain `browser` kind never sets it. It runs in the
page like the page's own scripts, under every rule of
[ADR-0021](0021-browser-source.md) and [ADR-0048](0048-sandboxed-browser-helper.md);
it gives the page nothing more.

**2. The `youtube_chat` source follows a channel.** Its `video` setting ("Live video or
channel") also takes a channel's `@handle` or youtube.com channel link. Such a source
opens `https://www.youtube.com/robots.txt`, a small static page on the origin of the
channel's pages, kept hidden. Its script reads the channel's `/live` page there with
`fetch`, the way a browser opens it, and moves to the popout chat of the video that
page names, live or upcoming. In the chat it keeps reading the `/live` page, every
2 minutes (every 30 s while nothing is live), and moves to the next stream's chat when
the page names another video. Nothing is signed in, no API is called, and nothing is
sent anywhere but YouTube's own pages.

**3. The source has a `view`: chat log, latest message or emoji wall.** "Chat log" is
the page as it was. "Latest message" hides every message but the newest (text, Super
Chat, Super Sticker, membership or gift). "Emoji wall" hides the chat and floats the
emoji of each new message, YouTube's images and any left as text, up a transparent
layer: at most 6 a message and 150 at once, and none for the history the chat loads
with. The script does both. Changing the view reopens the page.

<a id="consequences"></a>
## Consequences
- A channel's source is set once and works stream after stream, as ADR-0051 planned.
- The views give a scene the usual chat overlays without a separate tool.
- **It depends on YouTube's pages.** The live video is read from the `/live` page's
  markup (its canonical link, its player's video details, or its current-video
  endpoint), and the views from the popout page's element names. If YouTube changes
  them, channel follow finds no video and the views show the chat as it is, until the
  script is updated. The script is plain text in `jstream-sources`, easy to change.
- The `/live` page is about 1 MB, so a followed channel costs about 30 MB an hour while
  its chat shows, and about 120 MB an hour while it waits for a stream.
- Where YouTube asks for cookie consent first, reading the `/live` page may fail, and a
  channel's source then shows nothing; a video link still works.
- The script runs in whatever page the frame shows after a load. It does nothing outside
  `www.youtube.com`.
- No test in CI runs the script, which needs a browser and YouTube. Its Rust side, the
  setting's parsing and the script's call, is unit tested.
