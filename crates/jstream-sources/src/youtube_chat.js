// The `youtube_chat` source's built-in script (crates/jstream-sources/src/youtube_chat.rs).
// JStream runs it in the page after the custom CSS on every load, as
// `(<this function>)(<settings as JSON>)`. It reads only YouTube's public pages, with no
// sign-in, and sends nothing anywhere.
//
// cfg.view: "chat" (the chat log), "latest" (only the newest message) or "emoji" (the
//   emoji of new messages float up a transparent wall; the messages are hidden).
// cfg.channel: null, or the channel's path on youtube.com ("@handle", "channel/UC…",
//   "c/name" or "user/name"). The page then starts on youtube.com's robots.txt, a small
//   page on the same origin as the channel's, reads the channel's /live page, and moves
//   to the popout chat of the live (or upcoming) video it names. It keeps reading it, so
//   the next stream's chat replaces this one's.
(function (cfg) {
  'use strict';
  if (window.__jstreamChat) {
    return;
  }
  window.__jstreamChat = true;

  var POPOUT = 'https://www.youtube.com/live_chat?is_popout=1&v=';
  // How often the channel's /live page is read: while waiting for a stream, and while
  // one's chat shows. The page is large (about 1 MB), so a shown chat checks less often.
  var WAITING_MS = 30000;
  var SHOWING_MS = 120000;
  // The emoji wall: the most emoji one message adds, and the most on the wall at once.
  var EMOJI_PER_MESSAGE = 6;
  var EMOJI_AT_ONCE = 150;
  // Messages the chat loads with (its recent history) are not new: added this soon after
  // the list appears, they aren't thrown on the wall.
  var SETTLE_MS = 3000;

  var onPopout = location.hostname === 'www.youtube.com' && location.pathname === '/live_chat';
  var shown = onPopout ? new URLSearchParams(location.search).get('v') : null;

  function addStyle(id, text) {
    var style = document.getElementById(id);
    if (!style) {
      style = document.createElement('style');
      style.id = id;
      (document.head || document.documentElement).appendChild(style);
    }
    style.textContent = text;
  }

  // ---- Channel follow ----------------------------------------------------------------

  // The video a channel's /live page shows, or null when it shows the channel (nothing
  // live or scheduled). YouTube names it in several places; any one will do.
  function liveVideo(html) {
    var patterns = [
      /<link rel="canonical" href="https:\/\/www\.youtube\.com\/watch\?v=([A-Za-z0-9_-]{6,64})"/,
      /"videoDetails":\{"videoId":"([A-Za-z0-9_-]{6,64})"/,
      /"currentVideoEndpoint":\{.{0,1000}?"url":"\/watch\?v=([A-Za-z0-9_-]{6,64})/,
    ];
    for (var i = 0; i < patterns.length; i++) {
      var match = html.match(patterns[i]);
      if (match) {
        return match[1];
      }
    }
    return null;
  }

  function follow() {
    var path = cfg.channel.split('/').map(encodeURIComponent).join('/');
    function check() {
      fetch('/' + path + '/live', { cache: 'no-store' })
        .then(function (response) {
          return response.ok ? response.text() : '';
        })
        .then(function (html) {
          var id = liveVideo(html);
          if (id && id !== shown) {
            location.replace(POPOUT + id);
            return;
          }
          setTimeout(check, shown ? SHOWING_MS : WAITING_MS);
        })
        .catch(function () {
          setTimeout(check, shown ? SHOWING_MS : WAITING_MS);
        });
    }
    check();
  }

  if (cfg.channel) {
    if (!onPopout) {
      // The starting page (or any other the frame shows) stays out of the picture.
      addStyle('jstream-chat-wait', 'html { visibility: hidden !important; }');
    }
    if (location.hostname === 'www.youtube.com') {
      follow();
    }
  }
  if (!onPopout) {
    return;
  }

  // ---- The chat's messages -----------------------------------------------------------

  // The message kinds: text, Super Chats and Stickers, memberships and gifts. Not the
  // chat's own notices ("Welcome to live chat!") or placeholders.
  function isMessage(node) {
    if (node.nodeType !== 1) {
      return false;
    }
    var tag = node.tagName.toLowerCase();
    return (
      tag === 'yt-live-chat-text-message-renderer' ||
      tag === 'yt-live-chat-paid-message-renderer' ||
      tag === 'yt-live-chat-paid-sticker-renderer' ||
      tag === 'yt-live-chat-membership-item-renderer' ||
      tag === 'yt-gift-message-view-model'
    );
  }

  // Calls `added(node, settled)` for each message the chat's list gains, `settled`
  // false for the history it loads with, and `ready(items)` once the list exists. The
  // list can be replaced (switching Top chat and Live chat), so it is looked for again.
  function watch(added, ready) {
    var list = null;
    var observer = new MutationObserver(function (records) {
      var settled = Date.now() >= settleAt;
      records.forEach(function (record) {
        record.addedNodes.forEach(function (node) {
          if (isMessage(node)) {
            added(node, settled);
          }
        });
      });
    });
    var settleAt = 0;
    function find() {
      var items = document.querySelector('yt-live-chat-item-list-renderer #items');
      if (items && items !== list) {
        observer.disconnect();
        list = items;
        settleAt = Date.now() + SETTLE_MS;
        observer.observe(items, { childList: true });
        if (ready) {
          ready(items);
        }
      }
    }
    find();
    setInterval(find, 1000);
  }

  if (cfg.view === 'latest') {
    addStyle(
      'jstream-chat-view',
      'yt-live-chat-item-list-renderer #items > :not([jstream-latest]) { display: none !important; }'
    );
    var latest = null;
    var mark = function (node) {
      if (latest) {
        latest.removeAttribute('jstream-latest');
      }
      latest = node;
      node.setAttribute('jstream-latest', '');
    };
    watch(mark, function (items) {
      var nodes = Array.prototype.filter.call(items.children, isMessage);
      if (nodes.length) {
        mark(nodes[nodes.length - 1]);
      }
    });
  } else if (cfg.view === 'emoji') {
    addStyle(
      'jstream-chat-view',
      'yt-live-chat-app { opacity: 0 !important; }' +
        '#jstream-emoji-wall { position: fixed; inset: 0; overflow: hidden; pointer-events: none;' +
        ' z-index: 2147483647; --jstream-emoji-size: clamp(28px, 9vmin, 128px); }' +
        '#jstream-emoji-wall > * { position: absolute; bottom: 0; width: var(--jstream-emoji-size);' +
        ' height: var(--jstream-emoji-size); font-size: calc(var(--jstream-emoji-size) * 0.85);' +
        ' line-height: var(--jstream-emoji-size); text-align: center; object-fit: contain;' +
        ' opacity: 0; will-change: transform, opacity;' +
        ' animation: jstream-emoji-rise var(--jstream-rise) linear forwards; }' +
        '@keyframes jstream-emoji-rise {' +
        ' 0% { transform: translate(0, 100%) scale(var(--jstream-scale)); opacity: 0; }' +
        ' 8% { opacity: 1; } 75% { opacity: 1; }' +
        ' 100% { transform: translate(var(--jstream-drift), calc(-100vh - 100%)) scale(var(--jstream-scale)); opacity: 0; } }'
    );
    var wall = document.createElement('div');
    wall.id = 'jstream-emoji-wall';
    document.documentElement.appendChild(wall);
    var PICTOGRAPH = /\p{Extended_Pictographic}(?:️|‍\p{Extended_Pictographic}|[\u{1F3FB}-\u{1F3FF}])*/gu;
    // The message's emoji in order: YouTube draws them as images (alt is the emoji, or
    // a channel emoji's name), and any left as text are taken from the text.
    var emojiOf = function (node) {
      var message = node.querySelector('#message') || node;
      var found = [];
      var walker = document.createTreeWalker(message, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
      for (var part = walker.nextNode(); part && found.length < EMOJI_PER_MESSAGE; part = walker.nextNode()) {
        if (part.nodeType === 1 && part.tagName === 'IMG' && part.src) {
          found.push({ src: part.src, alt: part.alt || '' });
        } else if (part.nodeType === 3) {
          (part.data.match(PICTOGRAPH) || []).forEach(function (emoji) {
            found.push({ text: emoji });
          });
        }
      }
      return found.slice(0, EMOJI_PER_MESSAGE);
    };
    var launch = function (emoji, delay) {
      if (wall.childElementCount >= EMOJI_AT_ONCE) {
        return;
      }
      var el;
      if (emoji.src) {
        el = document.createElement('img');
        el.src = emoji.src;
        el.alt = emoji.alt;
      } else {
        el = document.createElement('span');
        el.textContent = emoji.text;
      }
      var size = 'var(--jstream-emoji-size)';
      el.style.left = 'calc((100% - ' + size + ') * ' + Math.random().toFixed(3) + ')';
      el.style.setProperty('--jstream-rise', (4 + Math.random() * 3).toFixed(2) + 's');
      el.style.setProperty('--jstream-drift', ((Math.random() - 0.5) * 30).toFixed(1) + 'vw');
      el.style.setProperty('--jstream-scale', (0.75 + Math.random() * 0.5).toFixed(2));
      el.style.animationDelay = delay + 'ms';
      el.addEventListener('animationend', function () {
        el.remove();
      });
      wall.appendChild(el);
    };
    watch(function (node, settled) {
      if (!settled) {
        return;
      }
      // Polymer fills the message in just after adding it.
      setTimeout(function () {
        emojiOf(node).forEach(function (emoji, i) {
          launch(emoji, i * 150);
        });
      }, 50);
    });
  }
});
