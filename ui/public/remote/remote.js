"use strict";

/*
 * The phone remote of Lumon TV: a swipe area and buttons that send keys, and a text field that follows the text entry
 * of the TV. Keys go to POST /api/key, text to POST /api/text, and GET /api/remote reports the entry that has focus.
 */

/** Finger travel in pixels that makes one arrow key; a longer drag repeats it. */
const STEP = 44;
/** A touch shorter than this, and moving less than TAP_SLOP, selects. */
const TAP_MS = 350;
const TAP_SLOP = 12;
/** How long a field focused for an expected text entry waits for the TV before it lets go. */
const ARM_MS = 1500;
/** Keys that wait to be sent at most; an older backlog is of no use to the TV. */
const MAX_QUEUE = 40;

const elements = {
    link: document.getElementById("link"),
    pad: document.getElementById("pad"),
    padLabel: document.getElementById("pad-label"),
    pulse: document.getElementById("pad-pulse"),
    entry: document.getElementById("entry"),
    entryLabel: document.getElementById("entry-label"),
    entryField: document.getElementById("entry-field"),
    entryCancel: document.getElementById("entry-cancel"),
};

const hints = {
    ArrowUp: document.querySelector(".hint-up"),
    ArrowDown: document.querySelector(".hint-down"),
    ArrowLeft: document.querySelector(".hint-left"),
    ArrowRight: document.querySelector(".hint-right"),
};

/* ---------- transport ---------- */

/** Sends in order, one request at a time; a text that waits is replaced by a newer one. */
function createSender(onResult) {
    const queue = [];
    let running = false;

    async function run() {
        if (running) return;
        running = true;
        while (queue.length > 0) {
            const job = queue.shift();
            try {
                const response = await fetch(job.url, {
                    method: "POST",
                    headers: { "content-type": "application/json" },
                    body: JSON.stringify(job.body),
                });
                onResult(response.ok);
            } catch (err) {
                queue.length = 0;
                onResult(false);
            }
        }
        running = false;
    }

    return {
        key(key) {
            if (queue.length < MAX_QUEUE) queue.push({ url: "/api/key", body: { key } });
            run();
        },
        text(text) {
            const last = queue[queue.length - 1];
            if (last && last.kind === "text") last.body = { text };
            else queue.push({ kind: "text", url: "/api/text", body: { text } });
            run();
        },
        get busy() {
            return running || queue.length > 0;
        },
    };
}

const sender = createSender((ok) => setLink(ok ? "online" : "offline"));

function setLink(state) {
    elements.link.dataset.state = state;
}

/* ---------- state of the TV ---------- */

/** What the TV reports: the open text entry ({ label, text, secret }) and whether Select would open one. */
let tv = { kb: null, entryNext: false, link: null };
let armTimer = 0;

function connect() {
    const source = new EventSource("/api/remote");
    source.onopen = () => setLink("online");
    source.onerror = () => setLink("offline");
    source.onmessage = (event) => {
        try {
            tv = Object.assign({ kb: null, entryNext: false, link: null }, JSON.parse(event.data));
        } catch (err) {
            return;
        }
        showEntry();
        showHandoff();
    };
}

/* ---------- a page the TV hands over ---------- */

/** While the TV shows a sign-in (MDBList), a button opens its page on the phone with the code filled in. */
function showHandoff() {
    const button = document.getElementById("handoff");
    const link = tv.link;
    const usable = link && typeof link.url === "string" && link.url.startsWith("https://");
    button.hidden = !usable;
    if (!usable) {
        button.removeAttribute("href");
        return;
    }
    button.href = link.url;
    button.textContent = link.label || "Open";
}

/* ---------- swipe area ---------- */

let gesture = null;

function flash(element, cls) {
    element.classList.remove(cls);
    // reading the layout restarts the animation
    void element.offsetWidth;
    element.classList.add(cls);
}

function fireDirection(key) {
    sender.key(key);
    const hint = hints[key];
    flash(hint, "fired");
    setTimeout(() => hint.classList.remove("fired"), 140);
}

function onPadDown(event) {
    if (gesture) return;
    elements.pad.setPointerCapture(event.pointerId);
    gesture = {
        id: event.pointerId,
        x: event.clientX, y: event.clientY,
        originX: event.clientX, originY: event.clientY,
        startedAt: performance.now(),
        moved: false,
    };
}

function onPadMove(event) {
    if (!gesture || event.pointerId !== gesture.id) return;
    let dx = event.clientX - gesture.originX;
    let dy = event.clientY - gesture.originY;
    while (Math.max(Math.abs(dx), Math.abs(dy)) >= STEP) {
        gesture.moved = true;
        if (Math.abs(dx) >= Math.abs(dy)) {
            fireDirection(dx > 0 ? "ArrowRight" : "ArrowLeft");
            gesture.originX += dx > 0 ? STEP : -STEP;
            // a turn needs a new run-up
            gesture.originY = event.clientY;
        } else {
            fireDirection(dy > 0 ? "ArrowDown" : "ArrowUp");
            gesture.originY += dy > 0 ? STEP : -STEP;
            gesture.originX = event.clientX;
        }
        dx = event.clientX - gesture.originX;
        dy = event.clientY - gesture.originY;
    }
    gesture.x = event.clientX;
    gesture.y = event.clientY;
}

function onPadUp(event) {
    if (!gesture || event.pointerId !== gesture.id) return;
    const held = performance.now() - gesture.startedAt;
    const travelled = Math.hypot(event.clientX - gesture.originX, event.clientY - gesture.originY);
    const tapped = !gesture.moved && held < TAP_MS && travelled < TAP_SLOP;
    const rect = elements.pad.getBoundingClientRect();
    gesture = null;
    if (!tapped) return;
    elements.pulse.style.left = `${event.clientX - rect.left}px`;
    elements.pulse.style.top = `${event.clientY - rect.top}px`;
    flash(elements.pulse, "fired");
    select();
}

function onPadCancel() {
    gesture = null;
}

/* ---------- keys ---------- */

/** Select. When it will open a text entry, the field takes focus now, from this touch, so that the keyboard rises with the entry. */
function select() {
    sender.key("Enter");
    if (tv.entryNext && !tv.kb) {
        elements.entryField.focus({ preventScroll: true });
        clearTimeout(armTimer);
        armTimer = setTimeout(() => {
            if (!tv.kb) elements.entryField.blur();
        }, ARM_MS);
    }
}

function onButton(event) {
    const button = event.target.closest("button[data-key]");
    if (!button || button.dataset.repeat) return;
    if (button.dataset.key === "Enter") select();
    else sender.key(button.dataset.key);
}

let repeatDelay = 0;
let repeatTick = 0;
function stopRepeat() {
    clearTimeout(repeatDelay);
    clearInterval(repeatTick);
    repeatDelay = 0;
    repeatTick = 0;
}
function onRepeatDown(event) {
    const button = event.target.closest("button[data-repeat]");
    if (!button) return;
    event.preventDefault();
    stopRepeat();
    const key = button.dataset.key;
    sender.key(key);
    repeatDelay = setTimeout(() => {
        repeatTick = setInterval(() => sender.key(key), 180);
    }, 380);
}

/* ---------- text entry ---------- */

let composing = false;
let openLabel = null;

/** Shows the field while the TV has an entry open, and follows its text unless this phone is changing it. */
function showEntry() {
    const kb = tv.kb;
    elements.entry.classList.toggle("open", kb !== null);
    if (kb === null) {
        openLabel = null;
        elements.entryField.blur();
        return;
    }
    clearTimeout(armTimer);
    elements.entryLabel.textContent = kb.label;
    elements.entryField.type = kb.secret ? "password" : "text";
    if (openLabel !== kb.label) {
        openLabel = kb.label;
        elements.entryField.value = kb.text;
        // the field may already have focus from the tap; otherwise one tap on it raises the keyboard
        elements.entryField.focus({ preventScroll: true });
    } else if (!composing && !sender.busy && !kb.secret && elements.entryField.value !== kb.text) {
        elements.entryField.value = kb.text;
    }
}

elements.entryField.addEventListener("compositionstart", () => { composing = true; });
elements.entryField.addEventListener("compositionend", () => {
    composing = false;
    sender.text(elements.entryField.value);
});
elements.entryField.addEventListener("input", (event) => {
    if (event.isComposing) return;
    sender.text(elements.entryField.value);
});

/** Done (and the keyboard's Done key): Enter finishes the text on the TV, as after a physical keyboard. */
elements.entry.addEventListener("submit", (event) => {
    event.preventDefault();
    sender.text(elements.entryField.value);
    sender.key("Enter");
    elements.entryField.blur();
});

/** Cancel: the TV closes an empty entry with Escape. */
elements.entryCancel.addEventListener("click", () => {
    elements.entryField.value = "";
    sender.text("");
    sender.key("Escape");
    elements.entryField.blur();
});

/** Keeps the field above the on-screen keyboard. */
function followKeyboard() {
    const viewport = window.visualViewport;
    if (!viewport) return;
    const inset = Math.max(0, window.innerHeight - viewport.height - viewport.offsetTop);
    document.documentElement.style.setProperty("--keyboard-inset", `${inset}px`);
    // the page itself never scrolls
    window.scrollTo(0, 0);
}

/* ---------- start ---------- */

elements.pad.addEventListener("pointerdown", onPadDown);
elements.pad.addEventListener("pointermove", onPadMove);
elements.pad.addEventListener("pointerup", onPadUp);
elements.pad.addEventListener("pointercancel", onPadCancel);
document.querySelector(".buttons").addEventListener("click", onButton);
const volumeBar = document.querySelector(".volume");
if (volumeBar) {
    volumeBar.addEventListener("click", onButton);
    volumeBar.addEventListener("pointerdown", onRepeatDown);
    volumeBar.addEventListener("pointerup", stopRepeat);
    volumeBar.addEventListener("pointercancel", stopRepeat);
    volumeBar.addEventListener("pointerleave", stopRepeat);
}
// a touch on the pad or a button must not drag the page or zoom it
document.addEventListener("gesturestart", (event) => event.preventDefault());
document.addEventListener("touchmove", (event) => {
    if (!event.target.closest(".entry-field")) event.preventDefault();
}, { passive: false });
if (window.visualViewport) {
    window.visualViewport.addEventListener("resize", followKeyboard);
    window.visualViewport.addEventListener("scroll", followKeyboard);
}
connect();
