// Line permalinks for the file view (#L42, #L10-L20).
//
// The server renders one row per line, each with an anchor, so #L42 jumps
// without JS. This script adds range selection, shown by a class on each
// selected row.
//
// Selecting lines also mirrors the range into a ?lines= query parameter
// (?lines=10-20#L10-L20). Fragments never reach the server, so this is
// what lets Slack/Discord link previews show the selected snippet.
(function () {
  "use strict";

  var surface = document.querySelector(".code-surface");
  if (!surface) return;

  var rows = surface.querySelectorAll(".code-row");
  var anchorLine = null;

  // Parse "#L42" or "#L42-L99" into a normalized inclusive range.
  function parseHash(hash) {
    var m = /^#L(\d+)(?:-L(\d+))?$/.exec(hash);
    if (!m) return null;
    var start = parseInt(m[1], 10);
    var end = m[2] === undefined ? start : parseInt(m[2], 10);
    if (start > end) {
      var t = start;
      start = end;
      end = t;
    }
    return { start: start, end: end };
  }

  // Fallback for links that carry ?lines= but no fragment.
  function parseQuery(search) {
    var m = /[?&]lines=(\d+)(?:-(\d+))?(?:&|$)/.exec(search);
    if (!m) return null;
    return parseHash("#L" + m[1] + (m[2] === undefined ? "" : "-L" + m[2]));
  }

  // The URL for a selection: query for the server, fragment for the page.
  function selectionUrl(a, b) {
    var range = a === b ? String(a) : a + "-" + b;
    var hash = a === b ? "#L" + a : "#L" + a + "-L" + b;
    return window.location.pathname + "?lines=" + range + hash;
  }

  function applySelection(initial) {
    var sel =
      parseHash(window.location.hash) || parseQuery(window.location.search);
    var start = 0;
    var end = -1;
    if (sel && sel.start <= rows.length) {
      start = sel.start;
      end = Math.min(sel.end, rows.length);
    }
    var first = null;
    for (var i = 0; i < rows.length; i++) {
      var selected = i + 1 >= start && i + 1 <= end;
      rows[i].classList.toggle("selected", selected);
      if (selected && !first) first = rows[i];
    }
    if (first) {
      if (initial) first.scrollIntoView({ block: "center" });
      document.dispatchEvent(
        new CustomEvent("quire:lines-selected", {
          detail: { start: start, end: end },
        })
      );
    }
  }

  surface.addEventListener("click", function (ev) {
    var num = ev.target.closest(".code-line-num");
    if (!num) return;
    // The href exists so the number can be copied as a link; following it
    // would scroll the clicked line under the viewport edge.
    ev.preventDefault();
    var line = parseInt(num.dataset.line, 10);
    var url;
    if (ev.shiftKey && anchorLine !== null) {
      url = selectionUrl(Math.min(anchorLine, line), Math.max(anchorLine, line));
    } else {
      anchorLine = line;
      url = selectionUrl(line, line);
    }
    history.pushState(null, "", url);
    applySelection(false);
  });

  // pushState skips hashchange; history traversal can fire either or both.
  window.addEventListener("hashchange", function () {
    applySelection(false);
  });
  window.addEventListener("popstate", function () {
    applySelection(false);
  });

  applySelection(true);
})();
