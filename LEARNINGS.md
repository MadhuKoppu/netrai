# What building Netrai taught

Notes on the decisions that turned out to matter, including the mistakes.

## 1. Proof is only as good as your idea of "visible"

The first version called a quote visible if it appeared in the rendered text. A test page with one `opacity:0` sentence broke that: the invisible sentence was reported as visible, in the very feature the project is named for. Fixing it properly meant fetching linked stylesheets, resolving the cascade for the dozen properties that hide text, and evaluating media queries. If a stylesheet cannot be loaded, the result now says so.

Text styled to be invisible still appears in the normal page output, with a warning, because pages often start content at zero opacity and fade it in. Only `prove` treats it as hidden.

*Lesson: write the attack against your main claim before you write the README.*

## 2. Time in a page is just a number

Most waiting in a headless browser is waiting for timers. Netrai keeps its own clock. While a request is in flight, the clock runs at real speed. When nothing is in flight, it jumps to the next timer. A page that sleeps 2.5 seconds finishes at once, and "is the page done?" gets a clear answer: no requests, and no timers due within the settle budget.

Two refinements came from real sites. A page that says "Loading..." gets more time, because it has told you it is not done. And when the budget runs out, the page's clock has to move to the end of it: at first it stayed at the last timer, so asking for more time never got any further.

One trap: code that loops until `Date.now()` moves would hang, so every reading of the clock nudges it forward slightly.

## 3. Determinism has to be complete

Recording responses is not enough to replay a page. Scripts also read the clock, `Math.random()` and `crypto`, and responses arrive in a different order each run. A replay fixes all four. Leave one out and the output usually matches, which is worse than never matching.

It paid for itself at once. The first broken real page was recorded once and debugged from the tape, with no further load on the site.

## 4. Tell an agent what changed, not what is there

After a click, a full snapshot costs a lot of tokens and hides the news. A line diff of the snapshot is short and answers the question the agent has. The same goes for noise: a failed call to an advertising server is left out, or it would be in every answer. It only works if element numbers never change while the page is open, and if each control has a line to itself.

The most useful reply is the dullest one: `nothing on the page changed`. Without it, an agent assumes the click worked.

## 5. Loading is not reading

A 429 with an empty body, a sign-in form and a "checking your browser" page all load without error. Treating them as content produces confident nonsense downstream. Naming the outcome costs a few checks and saves the caller from guessing.

## 6. Frameworks test the corners of the DOM

- React shadows `value` on each input to track changes. Typing has to call the setter on the prototype, or React ignores the event.
- React and jQuery both listen high in the tree. Marking every element with a click listener as a control floods the snapshot, so only leaf-like ones count.
- Old pages use an element's `id` as a global variable. It is ugly and in the standard, and pages break without it.

- Sanitizers remove nodes while iterating. A `NodeIterator` that loses its place then leaves the rest unsanitized: DOMPurify kept an `onerror` attribute until this was fixed.
- A property on the wrong prototype is a real bug. `nodeName` lived on `Element` instead of `Node`, and that alone blanked every Greenhouse job page.

## 7. Borrow checking moved to run time bites at the edges

The page state sits in a `RefCell` because JavaScript calls back into Rust at any moment. Every unit test passed, then most of the end-to-end tests crashed on two lines that looked harmless: in an `if let`, a temporary borrow lives until the end of the block. Taking the value in its own statement fixed both.

*Lesson: unit tests could not have found this. Tests that run the real binary did, on the first run.*

## 8. Things left out on purpose

Disguising the browser as a person's Chrome is a common request. It turns the project into an arms race and puts it at odds with the sites it reads. Netrai says what it is, can obey robots.txt, and reports a bot check as a bot check.

## 9. Draw late, and only when asked

Most reading needs no layout, so none is done until a picture, a proof, a DevTools client or a labelled control asks for it. Then the live document is copied into the layout engine, laid out, and kept until the page changes. A plain read still takes milliseconds.

## 10. To support a tool, run the tool

The DevTools protocol is large and its documents do not say which parts a client depends on. The quickest guide was to connect the real Playwright and answer what it asked. Most of the work was not in the methods but in order: which event comes before which reply, and what a page that has not gone anywhere yet calls itself (Chrome's answer is `:`).

- Playwright refuses to act on a control with no size. The layout engine had no style for `<select>`, so forms failed because of one missing CSS rule.
- An always-visible `IntersectionObserver` is kind to a reader, because it triggers lazy loading. For a client that scrolls and waits for things to come into view, it has to tell the truth.
- Playwright swallows a refusal to intercept requests. A script would believe it had blocked something, so Netrai also says so on its own output.

## 11. An error can wait for someone else

After a harmless edit to the browser's own script, every module import failed with "unexpected line terminator in regexp". The JavaScript parser tries readings and drops the wrong ones, but it left the error of a failed try behind, and the next import tripped over it. The fix is two lines. Any page could have set it off.

*Lesson: when an error message has nothing to do with the code that failed, ask who was here before.*

## 12. The best feature was the least tested

Quote checking is the point of this project, and its tests passed. Then we stopped testing that it worked and started trying to fool it. It failed 36 of the first 56 tries.

Most failures had one cause: it asked the page's styles whether text was hidden, and there is always one more way to hide text. A list of tricks can only grow behind the tricksters. So the check now asks a different question: *does the picture change when these words are taken out?* One comparison replaced a dozen rules that were never written, and it catches tricks that nobody listed.

*Lesson: write the tests as someone who wants the wrong answer. When the fixes start to look like a list, look for the question behind it.*

## 13. The same page, two layouts

On the live Python documentation the check called a plain menu link hidden. Replayed from a tape, the same page was right every time. The only difference was time: live, the first layout ran before the stylesheet arrived, and the layout engine kept some boxes from that first try. Now, if anything arrived late, the layout starts again with everything at hand.

*Lesson: a recording that never fails is also evidence. It tells you the bug is in the timing.*

## 14. True and misleading

"Accepted for opened batteries" is on the shop's page word for word. The page says "not accepted for opened batteries". A yes or no check calls that proven, so an answer of `visible` can now carry a caution. The first version warned about any "not" in the sentence and was wrong so often on real pages that nobody would have read it. It now looks only at the words right around the quote.

## 15. Hold the camera still

To see whether words show, the page is drawn twice, the second time with those words left transparent. If the two pictures match there, nobody can see them. Before the first drawing the window was moved so that the words were in view. On a page too short to scroll that far, the layout engine quietly moved it back, but only before the second drawing. The whole page had shifted by five pixels, the pictures differed, and transparent text was called visible.

Letting the engine correct the window first looked like the fix and was not: it does not count text positioned below the rest of the page, so honest text down there became hidden. The window is now put back at the same spot before each drawing.

*Lesson: when two pictures are compared, first make sure that only one thing changed between them.*

## 16. A PDF is a list of places

A PDF does not hold sentences. It says "put this letter here", thousands of times, in an order that only usually matches reading. Words, lines, paragraphs and tables all have to be worked out from the distances between letters.

The same facts settle what a reader can see. Each letter comes with its place, size and colour, and so does every shape painted before and after it. White letters on white paper, letters under a white box and letters off the edge are found without drawing anything. Scans were the exception: their text is invisible on purpose, laid over a picture of the page. It is kept, with a caution, because it is a machine's guess at the picture.

One old habit nearly slipped through. A raised figure read as plain text turns 10 to the 20th into 1020. Raised digits after a digit are now written with ^, on web pages too.

*Lesson: when a format throws away the meaning, keep hold of the doubt as well as the guess.*

## 17. Names for people, numbers for certainty

An agent that already knows the steps should not need a round trip for each. `do` takes them together and finds controls by the labels people see. The danger is two buttons called Delete. It never picks one: it stops, lists both with their numbers, and says which steps it did not take. If any step is mistyped, it takes none.

*Lesson: a shortcut is safe only if it refuses to guess.*

## Map of the code

| File | Job |
| --- | --- |
| `dom.rs`, `selector.rs` | The document tree, HTML parsing and CSS selectors |
| `style.rs` | Which text the page hides |
| `js.rs`, `prelude.js` | The JavaScript engine, the clock and the browser environment pages see |
| `net.rs` | Requests, cookies, CORS, robots.txt, tapes and the private network guard |
| `extract.rs` | Markdown, text and snapshots |
| `page.rs` | A tab: loading, acting, outcomes and diffs |
| `passage.rs`, `proof.rs` | The page as a run of words, and checking quotes against it |
| `pdf.rs` | Turning a PDF into a page, and finding what it hides |
| `steps.rs` | Several actions given at once, in words |
| `session.rs` | Staying signed in between runs |
| `job.rs` | Job postings, an example of a reader for one kind of page |
| `layout.rs` | Layout, pictures, positions, and whether words can be seen, through Blitz |
| `cdp.rs`, `cdp.js` | The DevTools server for Playwright and Puppeteer |
| `mcp.rs`, `main.rs` | Tools for agents, and the command line |
| `skills/` | What an assistant is told about using all this |
