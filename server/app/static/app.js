/* FrameHub — Spectra 6 E-Ink Photo Frame Studio Frontend */

const state = {
  frames: [],
  activeFrameId: null,
  activeView: "home", // "home" | "frame"
  initialNavDone: false,
  photos: [],
  displays: [],
  boards: [],
  viewMode: "eink", // "eink" | "original"
  lightboxPhoto: null,
  lightboxMode: "eink",
  authRequired: false,
  user: null,
  frameFilter: "",
  adminData: null,
  friendsData: null,
  notesTargetFrameId: null,
  notesTargetFrameName: "",
  notes: [],
  revealedNsfwFrames: new Set(),
  revealedSensitivePhotos: new Set(),
  batchFiles: [],
};

function getDisplayProfile(profileId) {
  const found = state.displays.find((d) => d.id === profileId);
  if (found) return found;
  return {
    id: "spectra6_73",
    name: '7.3" E Ink Spectra 6 (800×480)',
    short_name: '7.3" Spectra 6',
    width: 800,
    height: 480,
    bpp: 4,
    supports_color: true,
    quant_palette: QUANT_PALETTE,
    preview_palette: PREVIEW_PALETTE,
  };
}

function activeDisplayProfile() {
  // Sending to a friend's frame: frame the photo for their screen.
  if (crop.friendDropTarget?.displayProfile) return getDisplayProfile(crop.friendDropTarget.displayProfile);
  const f = activeFrame();
  return getDisplayProfile(f?.display_profile || "spectra6_73");
}

function isSocialEnabled() {
  return !state.user || state.user.social_enabled !== false;
}

// The server picks the word from the person's circles (an admin setting): "Hidden" by default,
// "NSFW" for friends-only people. Frame-level "18+" wording follows the same choice.
function sensLabel() {
  return state.user?.sensitive_label || "Hidden";
}

// The word inside a sentence: "hidden photos", "NSFW photos".
function sensName() {
  const l = sensLabel();
  return l === "NSFW" ? "NSFW" : l.toLowerCase();
}

function familyWording() {
  return sensLabel() !== "NSFW";
}

function applySensitiveLabels() {
  const n = sensName();
  if ($("#sensitivePhotoText")) {
    $("#sensitivePhotoText").textContent = `Mark as ${n} (blurred here, kept off the screen in Guest Mode, and only people you allow can see it)`;
  }
  if ($("#batchSensitiveText")) {
    $("#batchSensitiveText").textContent = `Mark these as ${n} (blurred here, and only people you allow can see them)`;
  }
  if ($("#setGuestModeText")) {
    $("#setGuestModeText").textContent = `Guest Mode — keep ${n} photos off the screen when company visits`;
  }
  if ($("#frameMembersHint")) {
    $("#frameMembersHint").textContent = `By default, nobody else can browse your photos. If you share this frame with someone below, they still can’t see your ${n} photos unless you turn that on for them.`;
  }
  if ($("#setIsNsfwText")) {
    $("#setIsNsfwText").textContent = familyWording()
      ? "Hide this whole frame — previews stay blurred until revealed, and it’s left out of friend lists"
      : "Tag frame as NSFW (18+) — blurs previews until revealed & hides from friend lists";
  }
  if ($("#newFrameNsfwText")) {
    $("#newFrameNsfwText").textContent = familyWording()
      ? "Hide this frame (previews blurred by default)"
      : "Tag as NSFW (18+ blurred previews by default)";
  }
  if ($("#addMemberSensitiveText")) {
    $("#addMemberSensitiveText").textContent = `Also allow viewing ${n} photos (off by default)`;
  }
  updateMemberShareExplain();
}

function isAdminUser() {
  return !state.user || state.user.role === "admin";
}

function isOwnerActiveFrame() {
  const f = activeFrame();
  if (!f) return isAdminUser();
  return f.user_role === "owner" || f.user_role === "admin" || !state.user;
}

function canEditActiveFrame() {
  const f = activeFrame();
  if (!f) return isAdminUser();
  return f.user_role === "owner" || f.user_role === "editor" || f.user_role === "admin" || !state.user;
}

function fmtExpiresRemaining(iso) {
  if (!iso) return "";
  const ms = new Date(iso).getTime() - Date.now();
  if (ms <= 0) return "Expiring soon";
  const hrs = Math.ceil(ms / 3600000);
  if (hrs < 48) return `${hrs}h left`;
  const days = Math.ceil(hrs / 24);
  return `${days}d left`;
}

// Spectra 6 calibrated quantization + realistic pigment preview palettes
// Spectra 6 palette (mirrors server-rs/src/displays.rs; validated on real glass).
// Used only until /api/displays loads.
const QUANT_PALETTE = [
  [20, 20, 20],
  [242, 240, 234],
  [238, 212, 32],
  [195, 42, 34],
  [34, 82, 178],
  [44, 134, 62],
];

const PREVIEW_PALETTE = [
  [28, 28, 30],
  [239, 236, 228],
  [232, 206, 52],
  [184, 52, 42],
  [44, 88, 166],
  [52, 126, 70],
];

// Default tone settings (mirror imaging::DEFAULT_CONTRAST / DEFAULT_SATURATION).
const DEFAULT_CONTRAST = 1.08;
const DEFAULT_SATURATION = 1.25;

// Interactive Crop Studio state
const crop = {
  file: null,
  editingPhoto: null,
  friendDropTarget: null,
  img: null,
  rotatedCanvas: null,
  orientation: "landscape",
  rotateDeg: 0,
  fitMode: "fill", // "fill" | "contain"
  matteColor: "white", // "white" | "black"
  zoom: 1.0,
  offsetX: 0, // normalized pan offset (-0.5..0.5)
  offsetY: 0,
  brightness: 1.0,
  contrast: DEFAULT_CONTRAST,
  saturation: DEFAULT_SATURATION,
  dragging: false,
  dragStartX: 0,
  dragStartY: 0,
  startOffX: 0,
  startOffY: 0,
  previewTimer: null,
};

const $ = (sel) => document.querySelector(sel);
const $$ = (sel) => Array.from(document.querySelectorAll(sel));

function toast(msg) {
  const el = document.createElement("div");
  el.className = "toast";
  el.textContent = msg;
  $("#toastStack").appendChild(el);
  setTimeout(() => el.remove(), 3200);
}

function fmtBytes(n) {
  if (!n) return "0 KB";
  if (n < 1024 * 1024) return `${Math.round(n / 1024)} KB`;
  if (n >= 1024 ** 3) return `${(n / 1024 ** 3).toFixed(1)} GB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MB`;
}

function fmtRelative(iso) {
  if (!iso) return "Waiting for first sync";
  const diff = Math.max(0, (Date.now() - new Date(iso).getTime()) / 1000);
  if (diff < 60) return "Synced just now";
  if (diff < 3600) return `Synced ${Math.floor(diff / 60)}m ago`;
  if (diff < 86400) return `Synced ${Math.floor(diff / 3600)}h ago`;
  return `Synced ${Math.floor(diff / 86400)}d ago`;
}

async function api(url, opts = {}) {
  const fetchOpts = { ...opts };
  if (diary.on && url.startsWith("/api/") && !url.startsWith("/api/usage")) {
    const hdrs = new Headers(fetchOpts.headers || {});
    hdrs.set("X-App-Page", diaryCurrentPage());
    fetchOpts.headers = hdrs;
  }
  const res = await fetch(url, fetchOpts);
  if (res.status === 401 && !url.startsWith("/api/auth/")) {
    $("#loginModal").classList.remove("hidden");
    throw new Error("Please sign in to continue");
  }
  if (!res.ok) {
    let msg = `Request failed (${res.status})`;
    try {
      const data = await res.json();
      if (data.detail) msg = data.detail;
    } catch (_) {}
    if (diary.on && !url.startsWith("/api/usage")) {
      diaryRecord("error", { name: `${fetchOpts.method || "GET"} ${url.split("?")[0]}`, outcome: String(res.status), detail: msg });
    }
    const e = new Error(msg);
    e.status = res.status;
    e.retryAfter = Number(res.headers.get("Retry-After")) || 0;
    throw e;
  }
  return res.json();
}

function applyRoleVisibility() {
  const admin = isAdminUser();
  const social = isSocialEnabled();
  $$(".admin-only").forEach((el) => el.classList.toggle("hidden", !admin));
  $$(".social-only").forEach((el) => el.classList.toggle("hidden", !social));
  $("#openFlashBtn")?.classList.toggle("hidden", !admin);

  if (state.user) {
    $("#userChip").classList.remove("hidden");
    $("#userName").textContent = state.user.name || state.user.email;
    $("#userEmail").textContent = state.user.email || "";
    $("#userRoleBadge").textContent = admin ? "Admin" : "Member";
    const av = $("#userAvatar");
    const initial = (state.user.name || state.user.email || "U")[0].toUpperCase();
    av.textContent = "";
    if (state.user.avatar_url && state.user.avatar_url.startsWith("https://")) {
      const img = document.createElement("img");
      img.src = state.user.avatar_url;
      img.alt = "";
      img.referrerPolicy = "no-referrer";
      img.addEventListener("error", () => {
        av.textContent = initial;
      });
      av.appendChild(img);
    } else {
      av.textContent = initial;
    }
  } else {
    $("#userChip").classList.add("hidden");
  }
}

async function loadDisplays() {
  try {
    const res = await api("/api/displays");
    state.displays = res.displays || [];
    state.boards = res.boards || [];
    for (const selId of ["#setDisplayProfile", "#newFrameDisplay"]) {
      const sel = $(selId);
      if (!sel) continue;
      sel.innerHTML = "";
      for (const d of state.displays) {
        const opt = document.createElement("option");
        opt.value = d.id;
        opt.textContent = d.name;
        sel.appendChild(opt);
      }
    }
    for (const selId of ["#setBoardId", "#newFrameBoard", "#flashBoardSelect"]) {
      const sel = $(selId);
      if (!sel || !state.boards.length) continue;
      sel.innerHTML = "";
      for (const b of state.boards) {
        const opt = document.createElement("option");
        opt.value = selId === "#flashBoardSelect" ? b.key : b.board_id;
        opt.textContent = b.name;
        sel.appendChild(opt);
      }
    }
  } catch (_) {}
}

async function consumeSharedPwaPhoto() {
  const params = new URLSearchParams(window.location.search);
  if (params.get("shared_ready") !== "1") return;
  window.history.replaceState({}, "", "/");
  if (!("caches" in window)) return;
  try {
    const cache = await caches.open("framehub-shared-photo");
    const resp = await cache.match("/__shared_photo__");
    if (!resp) return;
    const blob = await resp.blob();
    const sharedName = decodeURIComponent(resp.headers.get("X-Shared-Name") || "shared-photo.jpg");
    await cache.delete("/__shared_photo__");
    const file = new File([blob], sharedName, { type: blob.type || "image/jpeg" });
    openUploadModal([file]);
    toast("Shared photo loaded — crop & send to your frame!");
  } catch (_) {}
}

// ---------- App error reporting (admin sees these in Admin -> Health) ----------
const clientErrSeen = new Set();
function reportClientError(message, source, line, col) {
  try {
    if (!state.user || clientErrSeen.size >= 5) return;
    const msg = String(message || "").slice(0, 300);
    if (!msg || clientErrSeen.has(msg)) return;
    // Only our own code: browser extensions and in-app browsers inject plenty of noise.
    if (source && !String(source).startsWith(window.location.origin)) return;
    clientErrSeen.add(msg);
    fetch("/api/client-errors", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      credentials: "same-origin",
      keepalive: true,
      body: JSON.stringify({ message: msg, source: source || "", line: line || null, col: col || null, page: state.activeView || "" }),
    }).catch(() => {});
  } catch (_) {}
}
window.addEventListener("error", (e) => {
  if (e.error || e.message) reportClientError(e.message || String(e.error), e.filename, e.lineno, e.colno);
});
window.addEventListener("unhandledrejection", (e) => {
  const r = e.reason;
  const stackFile = (r && r.stack && (r.stack.match(/https?:\/\/[^\s)]+/) || [])[0]) || "";
  // Failed API calls already show the person a message; only report real code errors.
  if (r && r.name && /Error$/.test(r.name) && r.name !== "Error") {
    reportClientError(`${r.name}: ${r.message}`, stackFile.replace(/:\d+:\d+$/, ""), null, null);
  }
});

function registerPwaServiceWorker() {
  if ("serviceWorker" in navigator) {
    navigator.serviceWorker.register("/sw.js").catch(() => {});
    // Tapping a notification while the app is already open lands here.
    navigator.serviceWorker.addEventListener("message", (e) => {
      if (e.data?.type === "framehub-open" && typeof e.data.url === "string") openDeepLink(e.data.url, false);
    });
  }
}

// "/?frame=<id>&review=1" (from a notification) opens that frame at its photos-to-approve list;
// "&notes=1" opens its notes instead, including on a friend's frame.
async function openDeepLink(href, cleanUrl) {
  let u;
  try {
    u = new URL(href, window.location.origin);
  } catch (_) {
    return;
  }
  if (u.origin !== window.location.origin) return;
  const adminTab = u.searchParams.get("admin");
  if (adminTab && adminTab !== "frames" && ADMIN_TABS.includes(adminTab) && isAdminUser()) {
    const adminFrame = u.searchParams.get("frame");
    await openAdminConsole(adminTab);
    if (adminTab === "fleet" && adminFrame) await openFramePage(adminFrame);
    return;
  }
  if (adminTab === "frames" && isAdminUser()) {
    if (cleanUrl) window.history.replaceState({}, "", "/");
    await openAdminConsole("fleet");
    await loadFleetHealth();
    const frames = state.adminData?.frames || [];
    const attention = FLEET_FILTERS.find(([k]) => k === "attention")[2];
    fleetUi.filter = frames.some(attention) ? "attention" : "all";
    renderAdminFleet(frames);
    return;
  }
  const frameId = u.searchParams.get("frame");
  if (!frameId) return;
  if (cleanUrl) window.history.replaceState({}, "", "/");
  if (!state.frames.some((f) => f.id === frameId)) {
    try {
      const d = await api("/api/frames");
      state.frames = d.frames || [];
    } catch (_) {}
  }
  const wantsNotes = u.searchParams.get("notes") === "1";
  if (!state.frames.some((f) => f.id === frameId)) {
    if (wantsNotes) await openFriendNotes(frameId);
    return;
  }
  await openFrameView(frameId);
  if (wantsNotes) {
    await openNotesDrawer();
    return;
  }
  if (u.searchParams.get("review") === "1") {
    const sec = $("#pendingDropsSection");
    if (sec && !sec.classList.contains("hidden")) sec.scrollIntoView({ behavior: "smooth", block: "start" });
    else toast("Nothing waiting — it's already been handled");
  }
}

// ---------- Phone notifications (Web Push) ----------
// status: "unsupported" | "needs-install" (iPhone/iPad Safari tab) | "blocked" | "off" | "on"
const pushUi = { status: "unsupported", deferredInstall: null, busy: false };

window.addEventListener("beforeinstallprompt", (e) => {
  e.preventDefault();
  pushUi.deferredInstall = e;
  renderNotifyUi();
});
window.addEventListener("appinstalled", () => {
  pushUi.deferredInstall = null;
  renderNotifyUi();
});

function isAppleMobile() {
  const ua = navigator.userAgent || "";
  return /iPhone|iPad|iPod/.test(ua) || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
}

function isStandaloneApp() {
  return window.matchMedia?.("(display-mode: standalone)").matches || navigator.standalone === true;
}

function pushSupported() {
  return "serviceWorker" in navigator && "PushManager" in window && "Notification" in window;
}

function b64urlToBytes(s) {
  const pad = "=".repeat((4 - (s.length % 4)) % 4);
  const raw = atob((s + pad).replace(/-/g, "+").replace(/_/g, "/"));
  return Uint8Array.from(raw, (c) => c.charCodeAt(0));
}

async function currentPushSubscription() {
  if (!pushSupported()) return null;
  const reg = await navigator.serviceWorker.ready;
  return reg.pushManager.getSubscription();
}

async function refreshPushStatus() {
  if (!state.user) return;
  if (isAppleMobile() && !isStandaloneApp()) pushUi.status = "needs-install";
  else if (!pushSupported()) pushUi.status = "unsupported";
  else if (Notification.permission === "denied") pushUi.status = "blocked";
  else {
    try {
      let sub = Notification.permission === "granted" ? await currentPushSubscription() : null;
      // If the server's push key changed, this subscription can't receive anything:
      // quietly re-subscribe with the new key (permission is already granted).
      if (sub) sub = await resubscribeIfKeyChanged(sub).catch(() => sub);
      pushUi.status = sub ? "on" : "off";
      // Keep the server's copy fresh (browsers rotate subscriptions now and then).
      if (sub) await sendSubscription(sub).catch(() => {});
    } catch (_) {
      pushUi.status = "off";
    }
  }
  renderNotifyUi();
}

async function resubscribeIfKeyChanged(sub) {
  const cfg = await api("/api/push/config");
  const want = b64urlToBytes(cfg.public_key);
  const have = sub.options?.applicationServerKey ? new Uint8Array(sub.options.applicationServerKey) : null;
  if (!have || (have.length === want.length && have.every((b, i) => b === want[i]))) return sub;
  await sub.unsubscribe().catch(() => {});
  const reg = await navigator.serviceWorker.ready;
  return reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: want });
}

async function sendSubscription(sub) {
  await api("/api/push/subscribe", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(sub.toJSON()),
  });
}

async function enablePush() {
  if (pushUi.busy) return;
  if (pushUi.status === "needs-install") {
    $("#installHelpModal").classList.remove("hidden");
    return;
  }
  if (pushUi.status === "blocked") {
    toast("Notifications are blocked for this site. Allow them in your browser's site settings, then try again.");
    return;
  }
  pushUi.busy = true;
  try {
    const perm = await Notification.requestPermission();
    if (perm !== "granted") {
      pushUi.status = perm === "denied" ? "blocked" : "off";
      renderNotifyUi();
      return;
    }
    const cfg = await api("/api/push/config");
    const reg = await navigator.serviceWorker.ready;
    let sub = await reg.pushManager.getSubscription();
    if (!sub) {
      sub = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: b64urlToBytes(cfg.public_key) });
    }
    await sendSubscription(sub);
    pushUi.status = "on";
    renderNotifyUi();
    toast("Notifications are on for this device");
    api("/api/push/test", { method: "POST" }).catch(() => {});
  } catch (err) {
    toast(err.message || "Couldn't turn on notifications");
  } finally {
    pushUi.busy = false;
  }
}

async function disablePush() {
  try {
    const sub = await currentPushSubscription();
    if (sub) {
      await api("/api/push/unsubscribe", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ endpoint: sub.endpoint }),
      }).catch(() => {});
      await sub.unsubscribe();
    }
    pushUi.status = "off";
    renderNotifyUi();
    toast("Notifications are off for this device");
  } catch (err) {
    toast(err.message);
  }
}

const NOTIFY_SNOOZE_KEY = "framehub_notify_snooze_until";

function notifySnoozed() {
  try {
    return Number(localStorage.getItem(NOTIFY_SNOOZE_KEY) || 0) > Date.now();
  } catch (_) {
    return false;
  }
}

// Only people who approve friend photos (frame owners/editors) need the nudge.
function approvesFriendPhotos() {
  return state.frames.some((f) => f.user_role === "owner" || f.user_role === "editor");
}

function renderNotifyUi() {
  const s = pushUi.status;
  const toggle = $("#notifyToggleBtn");
  if (toggle) {
    toggle.classList.toggle("hidden", !state.user || s === "unsupported");
    toggle.textContent = "Notifications";
    toggle.classList.toggle("is-on", s === "on");
    toggle.setAttribute("aria-pressed", s === "on" ? "true" : "false");
    toggle.title = s === "on" ? "Notifications are on for this device. Click to turn off." : "Turn on notifications for this device";
  }
  renderPendingNotifyHint();
  const card = $("#homeNotifyCard");
  if (!card) return;
  const show =
    (s === "off" || s === "needs-install") && approvesFriendPhotos() && !notifySnoozed() && isTourCompleted();
  card.classList.toggle("hidden", !show);
  if (!show) return;
  if (s === "needs-install") {
    $("#homeNotifyTitle").textContent = "Add FrameHub to your Home Screen";
    $("#homeNotifyCopy").textContent = "Then you'll hear about photos waiting for your OK, and new notes and replies.";
    $("#homeNotifyOnBtn").textContent = "Show me how";
  } else {
    $("#homeNotifyTitle").textContent = "Know when friends send something";
    $("#homeNotifyCopy").textContent = "Get a notification on this device for photos waiting for your OK, and new notes and replies.";
    $("#homeNotifyOnBtn").textContent = "Turn on";
  }
  $("#homeInstallBtn").classList.toggle("hidden", !(s === "off" && pushUi.deferredInstall));
}

// Under "Waiting for your approval": the moment a reminder is most obviously useful.
function renderPendingNotifyHint() {
  const s = pushUi.status;
  $("#pendingNotifyHint")?.classList.toggle("hidden", !(s === "off" || s === "needs-install"));
}

// Once a frame has nothing waiting, clear its notification from this device's tray too.
async function clearPendingNotifications(frameId) {
  if (!pushSupported()) return;
  try {
    const reg = await navigator.serviceWorker.ready;
    const list = await reg.getNotifications({ tag: `pending-${frameId}` });
    list.forEach((n) => n.close());
  } catch (_) {}
}

// Reading a frame's notes clears their notifications from this device's tray.
async function clearNoteNotifications(notes) {
  if (!pushSupported() || !notes.length) return;
  try {
    const tags = new Set(notes.map((n) => `note-${n.id}`));
    const reg = await navigator.serviceWorker.ready;
    (await reg.getNotifications()).forEach((n) => tags.has(n.tag) && n.close());
  } catch (_) {}
}

// Small "Made by" line under the sign-in card, configured per deployment.
function renderSigninCredit(credit) {
  const a = $("#signinCredit");
  if (!a) return;
  const ok = credit && credit.name && /^https:\/\//.test(credit.url || "");
  a.classList.toggle("hidden", !ok);
  if (!ok) return;
  a.href = credit.url;
  a.textContent = `Made by ${credit.name}`;
  const arrow = document.createElement("span");
  arrow.className = "signin-credit-arrow";
  arrow.setAttribute("aria-hidden", "true");
  arrow.textContent = "↗";
  a.appendChild(arrow);
}

async function initAuthAndLoad() {
  registerPwaServiceWorker();
  try {
    // "?app=1" lets the admin Health page count how many people use the home-screen app.
    const status = await api(`/api/auth/status${isStandaloneApp() ? "?app=1" : ""}`);
    state.authRequired = Boolean(status.auth_required);
    state.user = status.user || null;

    $("#googleSignInBtn").classList.toggle("hidden", !status.google_enabled);
    renderSigninCredit(status.credit);
    $("#loginForm").classList.toggle("hidden", !status.password_enabled && status.google_enabled);
    $("#authDivider").classList.toggle("hidden", !(status.google_enabled && status.password_enabled));
    $("#logoutBtn").classList.toggle("hidden", !state.authRequired || !status.authenticated);

    applyRoleVisibility();
    applySensitiveLabels();

    const params = new URLSearchParams(window.location.search);
    const banner = $("#signinBanner");
    if (params.get("invite") === "1" && banner) {
      banner.textContent = "You've been invited to FrameHub — click Continue with Google below to accept your invite.";
      banner.dataset.infoBanner = "true";
      banner.classList.remove("hidden");
      window.history.replaceState({}, "", "/");
    } else if (params.get("auth_error")) {
      const code = params.get("auth_error");
      const msg =
        code === "invite_required"
          ? "FrameHub is invite-only. Ask the administrator for a personal invite link."
          : code === "invite_invalid"
            ? "This invite link is expired, revoked, or has already been used."
            : `Sign-in error: ${code}`;
      if (banner) {
        delete banner.dataset.infoBanner;
        banner.textContent = msg;
        banner.classList.remove("hidden");
      }
      toast(msg);
      window.history.replaceState({}, "", "/");
    }

    if (status.auth_required && !status.authenticated) {
      $("#loginModal").classList.remove("hidden");
      if (status.password_enabled) setTimeout(() => $("#loginPassword")?.focus(), 80);
      return;
    }
    if (banner) {
      banner.classList.add("hidden");
      banner.textContent = "";
    }
    await loadDisplays();
    if (isSocialEnabled()) await refreshFriendsBadge();
    await loadFrames(false);
    renderGettingStartedBanners();
    if (isAdminUser()) initAdminUsageDiary();
    await consumeSharedPwaPhoto();
    await openDeepLink(window.location.href, true);
    refreshPushStatus();
  } catch (err) {
    toast(err.message);
  }
}

// ---------- Adaptive Home Hub & Data Loading ----------

function shouldOfferHome() {
  const inc = (state.friendsData?.incoming || []).length;
  const acc = (state.friendsData?.accepted || []).length;
  return state.frames.length !== 1 || inc > 0 || acc > 0;
}

function hasAnyEditableFrame() {
  return state.frames.some((f) => f.user_role === "owner" || f.user_role === "editor" || f.user_role === "admin" || !state.user);
}

let homeRefreshSeq = 0;

function openHomeView(skipRefresh = false) {
  state.activeView = "home";
  closeMobileSidebar();
  $("#homeView").classList.remove("hidden");
  $("#frameView").classList.add("hidden");
  $("#mobileFrameTitle").textContent = "FrameHub";
  $("#openUploadBtn").classList.add("hidden");
  $("#mobileUploadBtn").classList.add("hidden");
  renderSidebar();
  renderHomeView();
  diaryTrackScreenChange();

  if (!skipRefresh) {
    const seq = ++homeRefreshSeq;
    Promise.all([
      api("/api/frames").then((d) => { state.frames = d.frames || []; }).catch(() => {}),
      isSocialEnabled() ? refreshFriendsBadge() : Promise.resolve(),
    ]).then(() => {
      if (seq === homeRefreshSeq && state.activeView === "home") {
        renderSidebar();
        renderHomeView();
      }
    });
  }
}

async function openFrameView(frameId) {
  state.activeFrameId = frameId;
  state.activeView = "frame";
  closeMobileSidebar();
  $("#homeView").classList.add("hidden");
  $("#frameView").classList.remove("hidden");
  $("#backToHomeBtn")?.classList.toggle("hidden", !shouldOfferHome());
  await loadPhotos(frameId);
  diaryTrackScreenChange();
}

function makeAvatarEl(name, email, avatarUrl) {
  const av = document.createElement("div");
  av.className = "user-avatar";
  const initial = (name || email || "U")[0].toUpperCase();
  if (avatarUrl && avatarUrl.startsWith("https://")) {
    const img = document.createElement("img");
    img.src = avatarUrl;
    img.alt = "";
    img.referrerPolicy = "no-referrer";
    img.addEventListener("error", () => {
      av.textContent = initial;
    });
    av.appendChild(img);
  } else {
    av.textContent = initial;
  }
  return av;
}

function renderHomeView() {
  const fCount = state.frames.length;
  const accepted = state.friendsData?.accepted || [];
  const incoming = state.friendsData?.incoming || [];
  const friendBoards = friendFramesDeduped(accepted);

  const subParts = [`${fCount} frame${fCount === 1 ? "" : "s"}`];
  if (isSocialEnabled() && friendBoards.length > 0) {
    subParts.push(`${friendBoards.length} friend frame${friendBoards.length === 1 ? "" : "s"}`);
  }
  if (isSocialEnabled() && incoming.length > 0) {
    subParts.push(`${incoming.length} pending request${incoming.length === 1 ? "" : "s"}`);
  }
  $("#homeSummarySub").textContent = subParts.join(" · ");

  // 1. Inline Incoming Friend Requests Banner
  const reqSec = $("#homeRequestsSection");
  const reqList = $("#homeRequestsList");
  reqList.textContent = "";
  const showReqs = isSocialEnabled() && incoming.length > 0;
  reqSec.classList.toggle("hidden", !showReqs);
  if (showReqs) {
    for (const req of incoming) {
      const card = document.createElement("div");
      card.className = "home-request-card";

      const person = document.createElement("div");
      person.className = "home-request-person";
      const meta = document.createElement("div");
      const strong = document.createElement("strong");
      strong.textContent = `${req.name || req.email} wants to connect`;
      const em = document.createElement("div");
      em.className = "field-hint";
      em.style.margin = "2px 0 0";
      em.textContent = req.email;
      meta.append(strong, em);
      person.append(makeAvatarEl(req.name, req.email, req.avatar_url), meta);

      const acts = document.createElement("div");
      acts.className = "home-request-actions";
      const accBtn = document.createElement("button");
      accBtn.type = "button";
      accBtn.className = "btn-primary-pill btn-sm";
      accBtn.textContent = "Accept";
      accBtn.addEventListener("click", async () => {
        try {
          await api(`/api/friends/${req.friendship_id}/respond`, {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ action: "accept" }),
          });
          toast(`Connected with ${req.name || req.email}`);
          await refreshFriendsBadge();
          renderHomeView();
        } catch (err) {
          toast(err.message);
        }
      });
      const decBtn = document.createElement("button");
      decBtn.type = "button";
      decBtn.className = "btn-ghost btn-sm";
      decBtn.textContent = "Decline";
      decBtn.addEventListener("click", async () => {
        try {
          await api(`/api/friends/${req.friendship_id}/respond`, {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ action: "decline" }),
          });
          await refreshFriendsBadge();
          renderHomeView();
        } catch (err) {
          toast(err.message);
        }
      });
      acts.append(accBtn, decBtn);
      card.append(person, acts);
      reqList.appendChild(card);
    }
  }

  renderHomeCircleSuggestions();

  // 2. Your Frames Tile Grid
  const grid = $("#homeFramesGrid");
  const emptyBox = $("#homeEmptyFrames");
  grid.textContent = "";
  if (!fCount) {
    emptyBox.classList.remove("hidden");
    // People without a frame are first-class: they send photos and notes to friends' frames.
    const frameless = !isAdminUser() && isSocialEnabled();
    emptyBox.dataset.mode = frameless ? "frameless" : "owner";
    $("#homeEmptyHeading").textContent = isAdminUser() ? "No frames yet" : frameless ? "No frame of your own? No problem." : "Adopt your first frame";
    $("#homeEmptyCopy").textContent = frameless
      ? "Send photos and notes to the frames of friends and family in your circle. If you do have a frame, adopt it with the 6-character code shown on its screen."
      : "Adopt a frame using its 6-character claim code or create a new frame to start sharing photos.";
    $("#homeEmptyActionBtn").textContent = isAdminUser() ? "+ Create a frame" : frameless ? "Find people in your circle" : "Adopt a frame";
    $("#homeEmptySecondaryBtn")?.classList.toggle("hidden", !frameless);
    emptyBox.classList.toggle("compact", frameless);
  } else {
    emptyBox.classList.add("hidden");
    for (const f of state.frames) grid.appendChild(homeFrameRow(f));
  }

  // 3. Friends' Boards Section (1-tap Board Notes right on Home!)
  const frSec = $("#homeFriendsSection");
  // Without a frame of your own, friends' frames are the main thing you use: put them first.
  const framesSec = grid.closest(".home-section");
  const friendsFirst = !fCount && !isAdminUser();
  if (friendsFirst) framesSec.before(frSec);
  else framesSec.after(frSec);
  frSec.classList.toggle("friends-first", friendsFirst); // no divider when nothing sits above it
  // Discovery comes after the things you already use (your frames, friends' frames).
  const circleSec = $("#homeCircleSection");
  if (circleSec) (fCount || isAdminUser() ? frSec : framesSec).after(circleSec);
  const frGrid = $("#homeFriendsGrid");
  frGrid.textContent = "";
  const showFriends = isSocialEnabled() && accepted.length > 0;
  frSec.classList.toggle("hidden", !showFriends);
  if (showFriends) {
    if (!friendBoards.length) {
      const p = document.createElement("p");
      p.className = "field-hint";
      p.textContent = "None of your friends' frames are open to notes or photos yet.";
      frGrid.appendChild(p);
    } else {
      for (const entry of friendBoards) frGrid.appendChild(friendFrameCard(entry));
    }
  }
}

// Plain-language check-in health shared by the home rows.
function frameHealth(f) {
  if (!f.last_seen_at) return { cls: "idle", text: "Not set up yet", setup: true };
  const sinceS = (Date.now() - new Date(f.last_seen_at).getTime()) / 1000;
  const periodS = Math.max(1, f.refresh_hours || 24) * 3600;
  if (sinceS <= periodS + 1800) return { cls: "ok", text: `Checked in ${fmtSpan(sinceS)} ago` };
  if (sinceS <= periodS * 2 + 3600) return { cls: "late", text: `Running late · last seen ${fmtSpan(sinceS)} ago` };
  return { cls: "warn", text: `Not heard from in ${fmtSpan(sinceS)}` };
}

// Compact "Your frames" row: what's on the glass, name, one health line, one next step.
function homeFrameRow(f) {
  const row = document.createElement("article");
  row.className = "frame-row";
  row.tabIndex = 0;
  row.setAttribute("role", "button");
  row.setAttribute("aria-label", `Open ${f.name}`);

  const thumb = document.createElement("div");
  thumb.className = `frame-row-thumb${f.is_nsfw ? " nsfw-blur" : ""}`;
  if (f.cover_preview_url) {
    const img = document.createElement("img");
    img.src = f.cover_preview_url;
    img.alt = "";
    img.loading = "lazy";
    thumb.appendChild(img);
  } else {
    thumb.classList.add("is-empty");
    thumb.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="2"/><circle cx="9" cy="10" r="1.6"/><path d="m21 16-5-5-9 9"/></svg>';
  }

  const main = document.createElement("div");
  main.className = "frame-row-main";
  const top = document.createElement("div");
  top.className = "frame-row-top";
  const name = document.createElement("span");
  name.className = "frame-row-name";
  name.textContent = f.name;
  const count = document.createElement("span");
  count.className = "frame-row-count";
  count.textContent = `${f.photo_count || 0} photo${f.photo_count === 1 ? "" : "s"}`;
  top.append(name, count);

  const health = frameHealth(f);
  const status = document.createElement("div");
  status.className = "frame-row-status";
  const dot = document.createElement("span");
  dot.className = `fs-dot ${health.cls}`;
  const txt = document.createElement("span");
  const bits = [health.text];
  if (f.plugged_in) bits.push("Plugged in");
  else if (f.battery_pct != null && f.last_seen_at) bits.push(`${f.battery_pct}%`);
  txt.textContent = bits.join(" · ");
  if (!f.plugged_in && f.battery_pct != null && f.battery_pct <= 20) txt.classList.add("warn");
  status.append(dot, txt);
  main.append(top, status);

  const extras = [];
  if ((f.pending_friend_photos || 0) > 0) {
    extras.push({ t: `${f.pending_friend_photos} photo${f.pending_friend_photos === 1 ? "" : "s"} to approve`, cls: "attn" });
  }
  if (f.latest_note_body) {
    extras.push({ t: `“${f.latest_note_body}”${f.latest_note_author ? ` — ${f.latest_note_author}` : ""}`, cls: "note", note: true });
  }
  if (extras.length) {
    const ex = document.createElement("div");
    ex.className = "frame-row-extras";
    for (const e of extras) {
      const el = document.createElement(e.note ? "button" : "span");
      el.className = `frame-row-chip ${e.cls}`;
      el.textContent = e.t;
      if (e.note) {
        el.type = "button";
        el.addEventListener("click", (ev) => {
          ev.stopPropagation();
          openNotesDrawer(f.id, f.name);
        });
      }
      ex.appendChild(el);
    }
    main.appendChild(ex);
  }

  // One clear next step for frames that need it; otherwise a quiet chevron.
  const canSetUp = f.user_role === "owner" || f.user_role === "admin";
  let action;
  if (health.setup && canSetUp) {
    action = document.createElement("button");
    action.type = "button";
    action.className = "btn-secondary btn-sm frame-row-action";
    action.textContent = "Set up";
    action.addEventListener("click", async (ev) => {
      ev.stopPropagation();
      await openFrameView(f.id);
      openFlashModal();
    });
  } else if (!(f.photo_count > 0) && f.user_role !== "viewer") {
    action = document.createElement("button");
    action.type = "button";
    action.className = "btn-secondary btn-sm frame-row-action";
    action.textContent = "Add photos";
    action.addEventListener("click", (ev) => {
      ev.stopPropagation();
      openFrameView(f.id);
    });
  } else {
    action = document.createElement("span");
    action.className = "frame-row-chevron";
    action.setAttribute("aria-hidden", "true");
    action.textContent = "›";
  }

  row.append(thumb, main, action);
  row.addEventListener("click", () => openFrameView(f.id));
  row.addEventListener("keydown", (e) => {
    if (e.target === row && (e.key === "Enter" || e.key === " ")) {
      e.preventDefault();
      openFrameView(f.id);
    }
  });
  return row;
}

// Friends' frames, each listed once with everyone who shares it (a frame is a place,
// not a person: a frame two friends share is one card, not two).
function friendFramesDeduped(accepted) {
  const byId = new Map();
  for (const fr of accepted) {
    for (const frame of fr.frames || []) {
      const e = byId.get(frame.id) || { frame, owners: [] };
      e.owners.push(fr);
      byId.set(frame.id, e);
    }
  }
  return [...byId.values()].sort((a, b) => a.frame.name.localeCompare(b.frame.name));
}

function ownerNames(owners) {
  const first = owners.map((o) => (o.name || o.email || "Friend").split(" ")[0]);
  if (first.length <= 2) return first.join(" & ");
  return `${first.slice(0, -1).join(", ")} & ${first[first.length - 1]}`;
}

// "Den" owned by Lou -> "Lou's Den"; names that already say whose they are stay as-is.
function friendFrameLabel(frameName, owners) {
  if (owners.length !== 1) return frameName;
  const first = (owners[0].name || owners[0].email || "").split(" ")[0];
  if (!first || /['’]s\b/i.test(frameName) || frameName.toLowerCase().includes(first.toLowerCase())) return frameName;
  return `${first}'s ${frameName}`;
}

function friendFrameCard({ frame, owners }) {
  const card = document.createElement("article");
  card.className = "friend-frame-card";

  const head = document.createElement("div");
  head.className = "friend-frame-head";
  const faces = document.createElement("div");
  faces.className = "avatar-stack";
  owners.slice(0, 3).forEach((o) => faces.appendChild(makeAvatarEl(o.name, o.email, o.avatar_url)));
  const titles = document.createElement("div");
  titles.className = "friend-frame-titles";
  // Person first, then their frame ("Lou" / "Lou's Den"), so it reads as someone else's.
  const who = document.createElement("div");
  who.className = "friend-frame-owners";
  who.textContent = ownerNames(owners);
  const nm = document.createElement("div");
  nm.className = "friend-frame-name";
  nm.textContent = friendFrameLabel(frame.name, owners);
  titles.append(who, nm);
  head.append(faces, titles);

  // One line for notes: the latest note (or "No notes yet.") plus a link that opens them.
  const note = document.createElement("button");
  note.type = "button";
  note.className = `friend-frame-note${frame.latest_note_body ? "" : " empty"}`;
  const noteText = document.createElement("span");
  noteText.className = "fn-text";
  noteText.textContent = frame.latest_note_body
    ? `“${frame.latest_note_body}”${frame.latest_note_author ? ` — ${frame.latest_note_author}` : ""}`
    : "No notes yet.";
  const noteLink = document.createElement("span");
  noteLink.className = "fn-link";
  noteLink.textContent = frame.note_count > 0 ? `Notes (${frame.note_count}) ›` : "Leave a note ›";
  note.append(noteText, noteLink);
  note.setAttribute("aria-label", frame.note_count > 0 ? `Notes (${frame.note_count})` : "Leave a note");
  note.addEventListener("click", () => openNotesDrawer(frame.id, frame.name));

  card.append(head);
  if (frame.notes_allowed !== false) card.append(note);
  // One button per card, so it never wraps and every card lines up.
  if (frame.friend_photo_mode && frame.friend_photo_mode !== "off") {
    const acts = document.createElement("div");
    acts.className = "friend-frame-actions";
    const drop = document.createElement("button");
    drop.type = "button";
    drop.className = "btn-secondary btn-sm";
    drop.textContent = "Send a photo"; // the card's heading already names who it goes to
    drop.setAttribute("aria-label", `Send ${ownerNames(owners)} a photo`);
    drop.addEventListener("click", () => openFriendDropModal(frame, { name: ownerNames(owners) }));
    acts.appendChild(drop);
    card.appendChild(acts);
  }
  return card;
}

async function loadFrames(preserveSelection = true) {
  const data = await api("/api/frames");
  state.frames = data.frames || [];
  if (!preserveSelection || !state.frames.some((f) => f.id === state.activeFrameId)) {
    state.activeFrameId = state.frames[0]?.id || null;
  }

  // Adaptive initial landing: multi-frame or social users start on Home; 1-frame solo users jump straight in!
  if (!state.initialNavDone) {
    state.initialNavDone = true;
    if (shouldOfferHome()) {
      openHomeView(true);
      return;
    }
    state.activeView = "frame";
  }

  if (state.activeView === "home") {
    openHomeView(true);
    return;
  }

  $("#homeView").classList.add("hidden");
  $("#frameView").classList.remove("hidden");
  $("#backToHomeBtn")?.classList.toggle("hidden", !shouldOfferHome());
  renderSidebar();
  if (state.activeFrameId) {
    await loadPhotos(state.activeFrameId);
  } else {
    renderEmptyApp();
  }
}

async function loadPhotos(frameId) {
  const data = await api(`/api/frames/${frameId}/photos`);
  // Refresh frame record with latest counts
  const idx = state.frames.findIndex((f) => f.id === frameId);
  if (idx >= 0) state.frames[idx] = { ...state.frames[idx], ...data.frame };
  state.photos = data.photos || [];
  renderSidebar();
  renderStage();
  refreshActiveNotesBadge(frameId);
}

function activeFrame() {
  return state.frames.find((f) => f.id === state.activeFrameId) || null;
}

function renderSidebar() {
  const nav = $("#frameNav");
  nav.innerHTML = "";
  $("#frameSearchInput").classList.toggle("hidden", state.frames.length < 5);
  $("#navHomeBtn")?.classList.toggle("active", state.activeView === "home");
  $("#navHomeBtn")?.classList.toggle("hidden", !shouldOfferHome());

  const q = state.frameFilter.trim().toLowerCase();
  const visibleFrames = q
    ? state.frames.filter((f) => f.name.toLowerCase().includes(q) || (f.subtitle || "").toLowerCase().includes(q))
    : state.frames;

  for (const frame of visibleFrames) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = `frame-nav-item ${state.activeView === "frame" && frame.id === state.activeFrameId ? "active" : ""}`;
    // No battery reading doesn't mean unpaired: a frame can check in without one
    // (no fuel gauge, or its status report hasn't landed yet).
    const seenAgo = frame.last_seen_at ? (Date.now() - new Date(frame.last_seen_at).getTime()) / 1000 : NaN;
    const battText = frame.plugged_in ? "Plugged in"
      : frame.battery_pct != null ? `${frame.battery_pct}% bat`
      : Number.isFinite(seenAgo) ? `Seen ${fmtSpan(seenAgo)} ago`
      : frame.adoptable ? "Adoptable" : "Unpaired";

    btn.innerHTML = `
      <div class="frame-thumb ${frame.is_nsfw ? "nsfw-blur" : ""}">
        ${frame.cover_preview_url ? `<img src="${frame.cover_preview_url}" alt="" />` : "E6"}
      </div>
      <div class="frame-nav-meta">
        <div class="frame-nav-name"></div>
        <div class="frame-nav-sub"><span>${battText}</span>${frame.is_nsfw ? `<span class="nsfw-badge${familyWording() ? " is-family" : ""}" style="padding:1px 6px;font-size:9.5px;">${familyWording() ? "Hidden" : "18+"}</span>` : ""}</div>
      </div>
      <span class="count-pill">${frame.photo_count || 0}</span>
    `;
    btn.querySelector(".frame-nav-name").textContent = frame.name;
    btn.addEventListener("click", () => openFrameView(frame.id));
    nav.appendChild(btn);
  }

}

function renderEmptyApp() {
  cancelInlineRename();
  $("#renameFrameBtn").classList.add("hidden");
  $("#openSettingsBtn").classList.add("hidden");
  $("#openUploadBtn").classList.toggle("hidden", true);
  $("#frameTitle").textContent = isAdminUser() ? "No frames yet" : "Adopt your frame";
  $("#frameSubtitle").textContent = isAdminUser()
    ? "Create your first frame or adopt one in the sidebar"
    : "Click Adopt in the sidebar and enter your 6-character claim code";
  $("#telemetryRow").innerHTML = "";
  $("#photoGrid").innerHTML = "";
  $("#emptyState").classList.remove("hidden");
}

function startInlineRename() {
  const frame = activeFrame();
  if (!frame) return;
  $("#inlineRenameInput").value = frame.name;
  $("#titleDisplayRow").classList.add("hidden");
  $("#inlineRenameForm").classList.remove("hidden");
  const inp = $("#inlineRenameInput");
  inp.focus();
  inp.select();
}

function cancelInlineRename() {
  $("#inlineRenameForm").classList.add("hidden");
  $("#titleDisplayRow").classList.remove("hidden");
}

async function saveInlineRename(e) {
  e.preventDefault();
  const frame = activeFrame();
  if (!frame) return;
  const newName = $("#inlineRenameInput").value.trim();
  if (!newName) {
    toast("Frame name cannot be empty");
    return;
  }
  if (newName === frame.name) {
    cancelInlineRename();
    return;
  }
  try {
    await api(`/api/frames/${frame.id}`, {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ name: newName }),
    });
    cancelInlineRename();
    toast(`Renamed to "${newName}"`);
    await loadFrames(true);
  } catch (err) {
    toast(err.message);
  }
}

function fmtSpan(secs) {
  const s = Math.max(0, Math.round(secs));
  if (s < 3600) return `${Math.max(1, Math.round(s / 60))} min`;
  if (s < 86400) return `${Math.round(s / 3600)} hr`;
  const d = Math.round(s / 86400);
  return `${d} day${d === 1 ? "" : "s"}`;
}

const EINK_BIN_KB = 188; // one cached photo (800x480 4-bit = 192,000 bytes)

// Plain-language "what's on the glass and is it healthy" card above the gallery.
function renderFrameStatus(frame, approvedPhotos) {
  const box = $("#frameStatus");
  if (!box) return;
  if (!frame.last_seen_at) {
    box.classList.add("hidden");
    return;
  }
  box.classList.remove("hidden");

  // Thumbnail of the photo the frame reported it is showing.
  const thumb = $("#fsThumb");
  const img = $("#fsThumbImg");
  const cur = approvedPhotos.find((p) => p.id === frame.current_photo_id);
  // Same shields as the photo grid: 18+ frames stay blurred until revealed, and sensitive
  // photos until revealed (always in Guest Mode). A tap reveals; it never skips the shield.
  const nsfwShield = Boolean(cur && frame.is_nsfw && !state.revealedNsfwFrames.has(frame.id));
  const sensShield = Boolean(cur && cur.is_sensitive && (frame.guest_mode || !state.revealedSensitivePhotos.has(cur.id)));
  const isPrivate = nsfwShield || sensShield;
  thumb.classList.toggle("is-empty", !cur);
  thumb.classList.toggle("is-private", isPrivate);
  $("#fsThumbPrivate").classList.toggle("hidden", !isPrivate);
  if (cur) {
    img.src = cur.preview_url;
    img.classList.remove("hidden");
    thumb.onclick = () => {
      if (nsfwShield) {
        state.revealedNsfwFrames.add(frame.id);
        renderStage();
      } else if (sensShield) {
        if (frame.guest_mode) return;
        state.revealedSensitivePhotos.add(cur.id);
        renderStage();
      } else {
        openLightbox(cur);
      }
    };
    $("#fsTitle").textContent = cur.caption || "Untitled photo";
  } else {
    img.removeAttribute("src");
    img.classList.add("hidden");
    thumb.onclick = null;
    $("#fsTitle").textContent = frame.current_photo_id ? "A photo you can't view" : "Shows a photo after its next check-in";
  }

  // Check-in health: on time / running late / not heard from.
  const now = Date.now();
  const seenMs = new Date(frame.last_seen_at).getTime();
  const periodS = Math.max(1, frame.refresh_hours || 24) * 3600;
  const sinceS = (now - seenMs) / 1000;
  const untilS = periodS - sinceS;
  const dot = $("#fsDot");
  dot.className = "fs-dot";
  let line;
  if (sinceS <= periodS + 1800) {
    dot.classList.add("ok");
    line = `Checked in ${fmtSpan(sinceS)} ago · next update in about ${fmtSpan(Math.max(60, untilS))}`;
  } else if (sinceS <= periodS * 2 + 3600) {
    dot.classList.add("late");
    line = `Checked in ${fmtSpan(sinceS)} ago · next update is running late (it retries automatically)`;
  } else {
    dot.classList.add("warn");
    line = `Not heard from in ${fmtSpan(sinceS)} · check its Wi-Fi or battery`;
  }
  $("#fsCheckin").textContent = line;

  // Facts: battery, photos on the device vs album, storage room, firmware.
  const facts = $("#fsFacts");
  facts.textContent = "";
  const parts = [];
  if (frame.plugged_in) {
    parts.push({ t: frame.battery_pct != null ? `Plugged in · battery ${frame.battery_pct}%` : "Plugged in" });
  } else if (frame.battery_pct != null) {
    parts.push(frame.battery_pct <= 20 ? { warn: true, t: `Battery low (${frame.battery_pct}%)` } : { t: `Battery ${frame.battery_pct}%` });
  }
  if (frame.wifi_ssid) parts.push({ t: `On “${frame.wifi_ssid}” Wi-Fi` });
  const album = approvedPhotos.length;
  const onFrame = frame.cached_count ?? 0;
  if (album > 0) {
    parts.push({
      t: onFrame >= album
        ? album === 1 ? "Photo saved on the frame" : `All ${album} photos saved on the frame`
        : `${onFrame} of ${album} photos saved on the frame (the rest arrive at its next check-in)`,
    });
  }
  if (frame.storage_total_kb > 0) {
    const freeKb = Math.max(0, frame.storage_total_kb - (frame.storage_used_kb || 0));
    const room = Math.floor(freeKb / EINK_BIN_KB);
    const where = frame.storage_kind === "sdcard" ? "SD card" : "built-in memory";
    parts.push(room < 10
      ? { warn: true, t: room === 0 ? `Frame storage is full (${where}): older photos rotate out` : `Almost full: room for ${room} more photos (${where})` }
      : { t: `Room for ${room.toLocaleString()} more photos (${where})` });
  }
  if (frame.firmware_version) {
    const latest = frame.latest_firmware_version;
    parts.push({
      t: latest && frame.firmware_version !== latest
        ? `Firmware ${frame.firmware_version} (updating to ${latest} at a check-in)`
        : `Firmware ${frame.firmware_version} · up to date`,
    });
  }
  parts.forEach((p, i) => {
    if (i) facts.append(" · ");
    const el = document.createElement("span");
    if (p.warn) el.className = "warn";
    el.textContent = p.t;
    facts.appendChild(el);
  });
}

function renderStage() {
  const frame = activeFrame();
  if (!frame) return renderEmptyApp();

  const canEdit = canEditActiveFrame();
  const prof = activeDisplayProfile();
  cancelInlineRename();
  $("#renameFrameBtn").classList.toggle("hidden", !canEdit);
  $("#openSettingsBtn").classList.toggle("hidden", !canEdit);
  $("#openUploadBtn").classList.toggle("hidden", !canEdit);
  $("#mobileUploadBtn").classList.toggle("hidden", !canEdit);
  $("#openNotesBtn").classList.remove("hidden");
  $("#frameTitle").textContent = frame.name;
  $("#mobileFrameTitle").textContent = frame.name;
  $("#frameSubtitle").textContent = frame.subtitle || `${frame.slug}`;
  const dispBadge = $("#frameDisplayBadge");
  dispBadge.textContent = prof.short_name;
  dispBadge.classList.remove("hidden");
  const isNsfw = Boolean(frame.is_nsfw);
  const nsfwRevealed = state.revealedNsfwFrames.has(frame.id);
  const guestMode = Boolean(frame.guest_mode);
  const pendingPhotos = state.photos.filter((p) => p.approval_status === "pending");
  const approvedPhotos = state.photos.filter((p) => p.approval_status !== "pending");
  const hasSensitivePhotos = approvedPhotos.some((p) => p.is_sensitive);

  $("#frameNsfwBadge").classList.toggle("hidden", !isNsfw);
  $("#frameNsfwBadge").textContent = familyWording() ? "Hidden" : "18+ NSFW";
  $("#frameNsfwBadge").classList.toggle("is-family", familyWording());
  $("#frameGuestBadge")?.classList.toggle("hidden", !guestMode);
  const guestBtn = $("#toggleGuestModeBtn");
  if (guestBtn) {
    const showGuestBtn = canEdit && (hasSensitivePhotos || guestMode);
    guestBtn.classList.toggle("hidden", !showGuestBtn);
    guestBtn.classList.toggle("btn-guest-active", guestMode);
    guestBtn.textContent = guestMode ? "Guest Mode: On" : "Guest Mode";
  }
  const revealBtn = $("#toggleNsfwRevealBtn");
  revealBtn.classList.toggle("hidden", !isNsfw);
  revealBtn.textContent = familyWording()
    ? (nsfwRevealed ? "Blur again" : "Show hidden")
    : (nsfwRevealed ? "Blur NSFW" : "Reveal NSFW");
  $("#emptyDisplaySpec").textContent = `${prof.width} × ${prof.height} · ${prof.short_name}`;

  // Hide E-Ink/Original toggle when there are no approved photos yet
  $("#galleryViewToggle")?.classList.toggle("hidden", approvedPhotos.length === 0);

  // Calm single metadata line (no redundant double-pills or decorative colored chips)
  const metaParts = [];
  const rowEl = $("#telemetryRow");
  rowEl.textContent = "";
  // Battery + check-in live in the frame status card once the frame has synced.
  if (!frame.last_seen_at) metaParts.push("Not paired yet");
  metaParts.push(`Every ${frame.refresh_hours}h${frame.shuffle ? " · Shuffle" : ""}`);
  metaParts.push(`${approvedPhotos.length} photo${approvedPhotos.length === 1 ? "" : "s"}`);
  const summary = document.createElement("span");
  summary.className = "meta-summary-line";
  summary.textContent = metaParts.join(" · ");
  rowEl.appendChild(summary);
  renderFrameStatus(frame, approvedPhotos);

  // Pending Friend Photo Drops Review Banner (owners & editors only)
  const pendSec = $("#pendingDropsSection");
  const pendGrid = $("#pendingDropsGrid");
  if (pendSec && pendGrid) {
    pendGrid.textContent = "";
    const showPending = canEdit && pendingPhotos.length > 0;
    pendSec.classList.toggle("hidden", !showPending);
    if (canEdit && !pendingPhotos.length) clearPendingNotifications(frame.id);
    if (showPending) {
      $("#pendingDropsCount").textContent = `${pendingPhotos.length} pending`;
      for (const p of pendingPhotos) {
        const card = document.createElement("div");
        card.className = "pending-drop-card";
        const bust = p.sha256 ? `?v=${encodeURIComponent(p.sha256.slice(0, 12))}` : "";
        const thumb = document.createElement("div");
        thumb.className = "pending-drop-thumb";
        const img = document.createElement("img");
        img.src = p.preview_url + bust;
        img.alt = "";
        thumb.appendChild(img);
        const pendShield = (isNsfw && !nsfwRevealed) || (p.is_sensitive && !state.revealedSensitivePhotos.has(p.id));
        const reveal = () => {
          if (isNsfw && !nsfwRevealed) state.revealedNsfwFrames.add(frame.id);
          if (p.is_sensitive) state.revealedSensitivePhotos.add(p.id);
          renderStage();
        };
        if (pendShield) {
          thumb.classList.add("is-shielded");
          thumb.title = "Tap to view";
          thumb.addEventListener("click", reveal);
        }

        const body = document.createElement("div");
        body.className = "pending-drop-body";
        const cap = document.createElement("div");
        cap.className = "pending-drop-caption";
        // Their caption stays covered with the photo.
        cap.textContent = p.is_sensitive && pendShield ? `Marked ${sensLabel()}` : p.caption || "Photo from a friend";
        const pMeta = document.createElement("div");
        pMeta.className = "pending-drop-meta";
        const rem = fmtExpiresRemaining(p.expires_at);
        pMeta.textContent = `From ${p.sender_name || "Friend"}${rem ? ` · ${rem}` : ""}`;

        const acts = document.createElement("div");
        acts.className = "pending-drop-actions";
        const appBtn = document.createElement("button");
        appBtn.type = "button";
        appBtn.className = "btn-primary-pill btn-sm";
        // Nobody approves a marked photo without looking at it first. Decline always works.
        const lookFirst = p.is_sensitive && pendShield;
        appBtn.textContent = lookFirst ? "View photo" : "Approve & show next";
        appBtn.addEventListener("click", () => (lookFirst ? reveal() : approveFriendPhoto(p, true)));

        const decBtn = document.createElement("button");
        decBtn.type = "button";
        decBtn.className = "btn-ghost btn-sm";
        decBtn.textContent = "Decline";
        decBtn.addEventListener("click", () => deletePhoto(p));

        acts.append(appBtn, decBtn);
        body.append(cap, pMeta, acts);
        // Quiet shortcut: trust this friend from now on. Doesn't touch this photo.
        // (Marked photos always ask, so it isn't offered on those.)
        if (p.sender_user_id && !p.is_sensitive && isOwnerActiveFrame()) {
          const first = (p.sender_name || "this friend").split(" ")[0];
          const trust = document.createElement("button");
          trust.type = "button";
          trust.className = "pending-drop-trust";
          trust.textContent = `Always allow ${first}?`;
          trust.dataset.sender = p.sender_user_id;
          trust.addEventListener("click", async () => {
            try {
              await setFriendSenderRule(p.frame_id, p.sender_user_id, "auto");
              $$(".pending-drop-trust").forEach((el) => {
                if (el.dataset.sender === p.sender_user_id) el.hidden = true;
              });
              toast(`Done. ${first}'s next photos will show without asking. Change this in frame settings.`);
            } catch (err) {
              toast(err.message);
            }
          });
          body.appendChild(trust);
        }
        card.append(thumb, body);
        pendGrid.appendChild(card);
      }
    }
  }

  const grid = $("#photoGrid");
  const empty = $("#emptyState");

  if (!approvedPhotos.length) {
    grid.innerHTML = "";
    $("#emptyHeading").textContent = canEdit ? `Start filling ${frame.name}` : `${frame.name} is empty`;
    $("#emptyUploadBtn")?.classList.toggle("hidden", !canEdit);
    empty.classList.remove("hidden");
    return;
  }

  empty.classList.add("hidden");
  grid.innerHTML = "";

  for (const photo of approvedPhotos) {
    const card = document.createElement("article");
    card.className = "photo-card";
    const bust = photo.sha256 ? `?v=${encodeURIComponent(photo.sha256.slice(0, 12))}` : "";
    const imgSrc = (state.viewMode === "eink" ? photo.preview_url : photo.original_url) + bust;
    const isPort = photo.orientation === "portrait";
    const sensShielded = Boolean(photo.is_sensitive) && !state.revealedSensitivePhotos.has(photo.id);
    const nsfwShielded = isNsfw && !nsfwRevealed;
    const shielded = nsfwShielded || sensShielded;
    const shieldTitle = nsfwShielded ? (familyWording() ? "Hidden" : "18+ NSFW") : sensLabel();
    const dateStr = new Date(photo.created_at).toLocaleDateString(undefined, { month: "short", day: "numeric" });
    const isTemp = Boolean(photo.expires_at);
    const remStr = fmtExpiresRemaining(photo.expires_at);

    card.innerHTML = `
      <div class="photo-mat">
        <div class="photo-frame-wrap ${isPort ? "portrait" : ""} ${shielded ? "nsfw-shielded" : ""}">
          <img src="${imgSrc}" alt="" loading="lazy" />
          ${shielded ? `<div class="nsfw-cover"><span>${shieldTitle}</span><small>Click to reveal</small></div>` : ""}
          ${photo.pinned ? `<span class="pinned-badge">Next up</span>` : ""}
          ${isTemp ? `<span class="photo-origin-badge"></span>` : ""}
          ${canEdit ? `<div class="card-hover-actions">
            ${isTemp ? `<button class="card-action-btn keep-btn" type="button">Keep</button>` : ""}
            <button class="card-action-btn edit-btn" type="button">Edit</button>
            <button class="card-action-btn pin-btn" type="button">${photo.pinned ? "Unpin" : "Show next"}</button>
            <button class="card-action-btn del del-btn" type="button">Delete</button>
          </div>` : ""}
        </div>
      </div>
      <div class="photo-card-body">
        <div class="photo-caption"></div>
        <div class="photo-meta-line">
          <span>${dateStr} · ${photo.width}×${photo.height}</span>
          <span>${fmtBytes(photo.bytes_gz)} gz</span>
        </div>
      </div>
    `;

    // Landscape photos keep their screen's own shape (5:3 on most panels, 4:3 on the 7.09").
    if (!isPort && photo.width > 0 && photo.height > 0) {
      card.querySelector(".photo-frame-wrap").style.aspectRatio = `${photo.width} / ${photo.height}`;
    }

    const capEl = card.querySelector(".photo-caption");
    capEl.textContent = photo.caption || "Untitled memory";
    if (photo.is_sensitive) {
      const tag = document.createElement("span");
      tag.className = "photo-sensitive-tag";
      tag.textContent = guestMode ? "Hidden in Guest Mode" : sensLabel();
      capEl.appendChild(tag);
    }
    const originEl = card.querySelector(".photo-origin-badge");
    if (originEl) {
      originEl.textContent = `From ${photo.sender_name || "Friend"}${remStr ? ` · ${remStr}` : ""}`;
    }

    card.querySelector(".photo-frame-wrap").addEventListener("click", (e) => {
      if (e.target.closest("button")) return;
      if (nsfwShielded) {
        state.revealedNsfwFrames.add(frame.id);
        renderStage();
        return;
      }
      if (sensShielded) {
        state.revealedSensitivePhotos.add(photo.id);
        renderStage();
        return;
      }
      openLightbox(photo);
    });
    card.querySelector(".keep-btn")?.addEventListener("click", () => keepPhotoPermanently(photo));
    card.querySelector(".edit-btn")?.addEventListener("click", () => openEditPhotoModal(photo));
    card.querySelector(".pin-btn")?.addEventListener("click", () => togglePin(photo));
    card.querySelector(".del-btn")?.addEventListener("click", () => deletePhoto(photo));
    grid.appendChild(card);
  }
}

async function approveFriendPhoto(photo, pinNext = true) {
  try {
    await api(`/api/frames/${photo.frame_id}/photos/${photo.id}/approve`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ pin_next: pinNext }),
    });
    const guest = photo.is_sensitive && state.frames.find((f) => f.id === photo.frame_id)?.guest_mode;
    toast(guest ? "Approved. It'll show once Guest Mode is off." : pinNext ? "Approved & pinned to show next" : "Approved photo");
    await loadPhotos(state.activeFrameId);
  } catch (err) {
    toast(err.message);
  }
}

async function keepPhotoPermanently(photo) {
  try {
    await api(`/api/frames/${photo.frame_id}/photos/${photo.id}/keep`, { method: "POST" });
    toast("Saved permanently to your frame");
    if (state.lightboxPhoto && state.lightboxPhoto.id === photo.id) {
      state.lightboxPhoto.expires_at = null;
      updateLightboxView();
    }
    await loadPhotos(state.activeFrameId);
  } catch (err) {
    toast(err.message);
  }
}

async function togglePin(photo) {
  try {
    await api(`/api/frames/${photo.frame_id}/photos/${photo.id}/pin`, { method: "POST" });
    toast(photo.pinned ? "Unpinned photo" : "Pinned to display next on wakeup");
    await loadPhotos(state.activeFrameId);
  } catch (err) {
    toast(err.message);
  }
}

async function deletePhoto(photo) {
  try {
    await api(`/api/frames/${photo.frame_id}/photos/${photo.id}`, { method: "DELETE" });
    toast("Photo removed from album");
    closeModal("lightboxModal");
    await loadPhotos(state.activeFrameId);
  } catch (err) {
    toast(err.message);
  }
}

// ---------- Lightbox ----------

function openLightbox(photo) {
  state.lightboxPhoto = photo;
  state.lightboxMode = state.viewMode;
  updateLightboxView();
  $("#lightboxModal").classList.remove("hidden");
}

function updateLightboxView() {
  const p = state.lightboxPhoto;
  if (!p) return;
  const bust = p.sha256 ? `?v=${encodeURIComponent(p.sha256.slice(0, 12))}` : "";
  $("#lightboxTitle").textContent = p.caption || "Photo preview";
  $("#lightboxMeta").textContent = `${p.width}×${p.height} · ${fmtBytes(p.bytes_gz)} compressed (${fmtBytes(p.bytes_raw)} raw E6)`;
  $("#lightboxImg").src = (state.lightboxMode === "eink" ? p.preview_url : p.original_url) + bust;
  $("#lbEinkBtn").classList.toggle("active", state.lightboxMode === "eink");
  $("#lbOrigBtn").classList.toggle("active", state.lightboxMode === "original");
  $("#lbPinBtn").textContent = p.pinned ? "Unpin" : "Show next";
  const canEdit = canEditActiveFrame();
  $("#lbKeepBtn")?.classList.toggle("hidden", !(canEdit && p.expires_at));
  $("#lbEditBtn")?.classList.toggle("hidden", !canEdit);
  $("#lbPinBtn")?.classList.toggle("hidden", !canEdit);
  $("#lbDeleteBtn")?.classList.toggle("hidden", !canEdit);
}

// ---------- Upload & Interactive Crop Studio ----------

function openFriendDropModal(frame, friend) {
  closeMobileSidebar();
  resetCropStudio();
  crop.friendDropTarget = {
    frameId: frame.id,
    frameName: frame.name,
    friendName: friend.name || friend.email,
    mode: frame.friend_photo_mode || "approve",
    displayProfile: frame.display_profile || "spectra6_73",
    allowNsfw: Boolean(frame.allow_nsfw),
  };
  // The server renders for the friend's frame shape, so crop for it too.
  setOrientation(frame.orientation === "portrait" ? "portrait" : "landscape");
  $("#uploadModalTitle").textContent = `Send photo to ${frame.name}`;
  $("#uploadTargetsGroup")?.classList.add("hidden");
  $("#pinImmediateLabel")?.classList.add("hidden");
  $("#sensitivePhotoLabel")?.classList.toggle("hidden", !crop.friendDropTarget.allowNsfw);
  $("#sensitivePhotoText").textContent = `Mark as ${sensName()} (blurred until they tap to view it, and it always needs their OK)`;
  $("#friendDropDurationGroup")?.classList.remove("hidden");
  renderFriendDropHint();
  $("#uploadModal").classList.remove("hidden");
}

function renderFriendDropHint() {
  const hint = $("#friendDropPrivacyHint");
  const t = crop.friendDropTarget;
  if (!hint || !t) return;
  const marked = t.allowNsfw && $("#sensitivePhotoCheckbox")?.checked;
  hint.textContent =
    t.mode === "auto" && !marked
      ? `Displays briefly on ${t.friendName}'s frame, then removes itself. Their album stays private.`
      : `Sent to ${t.friendName} for quick approval before appearing. Their album stays private.`;
}

function openUploadModal(preloadedFiles = null) {
  closeMobileSidebar();
  resetCropStudio();
  populateFrameCheckboxes();
  const cur = activeFrame();
  if (cur) {
    setOrientation(cur.orientation || "landscape");
    $("#batchOrientation").value = cur.orientation || "landscape";
  }
  $("#uploadModal").classList.remove("hidden");
  if (preloadedFiles) handleSelectedFiles(preloadedFiles);
}

function resetCropStudio() {
  crop.file = null;
  crop.editingPhoto = null;
  crop.friendDropTarget = null;
  crop.img = null;
  crop.rotatedCanvas = null;
  state.batchFiles = [];
  crop.rotateDeg = 0;
  crop.fitMode = "fill";
  crop.matteColor = "white";
  crop.zoom = 1.0;
  crop.offsetX = 0;
  crop.offsetY = 0;
  crop.brightness = 1.0;
  crop.contrast = DEFAULT_CONTRAST;
  crop.saturation = DEFAULT_SATURATION;
  $("#uploadModalTitle").textContent = "Upload & frame photo";
  $("#uploadTargetsGroup")?.classList.remove("hidden");
  $("#pinImmediateLabel")?.classList.remove("hidden");
  $("#sensitivePhotoLabel")?.classList.remove("hidden");
  applySensitiveLabels(); // sending to a friend swaps in its own wording
  $("#friendDropDurationGroup")?.classList.add("hidden");
  $("#changeImageBtn")?.classList.remove("hidden");
  $("#zoomSlider").value = "1";
  $("#brightnessSlider").value = "1.0";
  $("#contrastSlider").value = String(DEFAULT_CONTRAST);
  $("#saturationSlider").value = String(DEFAULT_SATURATION);
  $("#valBrightness").textContent = "1.00";
  $("#valContrast").textContent = DEFAULT_CONTRAST.toFixed(2);
  $("#valSaturation").textContent = DEFAULT_SATURATION.toFixed(2);
  $("#captionInput").value = "";
  $("#pinImmediateCheckbox").checked = false;
  if ($("#sensitivePhotoCheckbox")) $("#sensitivePhotoCheckbox").checked = false;
  if ($("#batchSensitiveCheckbox")) $("#batchSensitiveCheckbox").checked = false;
  if ($("#friendDropDuration")) $("#friendDropDuration").value = "24";
  $("#fileInput").value = "";
  updateFitPillsUi();
  $("#uploadDropzone").classList.remove("hidden");
  $("#cropStudio").classList.add("hidden");
  $("#batchStudio").classList.add("hidden");
  $("#batchProgressWrap").classList.add("hidden");
  $("#submitUploadBtn").disabled = true;
  $("#submitUploadBtn").textContent = "Upload to frames";
}

function updateFitPillsUi() {
  const activeKey =
    crop.fitMode === "contain"
      ? crop.matteColor === "black"
        ? "contain_black"
        : "contain_white"
      : "fill";
  $$(".fit-pill-btn").forEach((b) => b.classList.toggle("active", b.dataset.fit === activeKey));
  const hint = $("#cropHint");
  if (hint) {
    hint.textContent =
      crop.fitMode === "contain"
        ? "Whole photo fitted with matte border · Zoom to reframe"
        : "Drag to reposition · Scroll or slide to zoom";
  }
}

function setFitSelection(key) {
  if (key === "contain_white") {
    crop.fitMode = "contain";
    crop.matteColor = "white";
  } else if (key === "contain_black") {
    crop.fitMode = "contain";
    crop.matteColor = "black";
  } else {
    crop.fitMode = "fill";
    crop.matteColor = "white";
  }
  crop.offsetX = 0;
  crop.offsetY = 0;
  updateFitPillsUi();
  if (crop.img) {
    drawCropCanvas();
    scheduleEinkPreview();
  }
}

function rebuildRotatedSource() {
  if (!crop.img) {
    crop.rotatedCanvas = null;
    return;
  }
  const deg = ((crop.rotateDeg % 360) + 360) % 360;
  const swap = deg === 90 || deg === 270;
  const c = document.createElement("canvas");
  c.width = swap ? crop.img.naturalHeight || crop.img.height : crop.img.naturalWidth || crop.img.width;
  c.height = swap ? crop.img.naturalWidth || crop.img.width : crop.img.naturalHeight || crop.img.height;
  const ctx = c.getContext("2d");
  ctx.translate(c.width / 2, c.height / 2);
  ctx.rotate((deg * Math.PI) / 180);
  ctx.drawImage(crop.img, -(crop.img.naturalWidth || crop.img.width) / 2, -(crop.img.naturalHeight || crop.img.height) / 2);
  crop.rotatedCanvas = c;
}

function rotateCrop(deltaDeg) {
  if (!crop.img) return;
  crop.rotateDeg = (crop.rotateDeg + deltaDeg + 360) % 360;
  crop.offsetX = 0;
  crop.offsetY = 0;
  rebuildRotatedSource();
  drawCropCanvas();
  scheduleEinkPreview();
}

function applySmartDefaultFit() {
  const src = crop.rotatedCanvas || crop.img;
  if (!src) return;
  const srcIsPortrait = src.height > src.width;
  const frameIsPortrait = crop.orientation === "portrait";
  if (srcIsPortrait !== frameIsPortrait) {
    crop.fitMode = "contain";
    crop.matteColor = "white";
  } else {
    crop.fitMode = "fill";
    crop.matteColor = "white";
  }
  updateFitPillsUi();
}

function applySavedRenderOpts(o) {
  crop.rotateDeg = [0, 90, 180, 270].includes(Number(o.rotate_deg)) ? Number(o.rotate_deg) : 0;
  rebuildRotatedSource();
  if (o.fit_mode === "fill" || o.fit_mode === "contain") {
    crop.fitMode = o.fit_mode;
    crop.matteColor = o.matte_color === "black" ? "black" : "white";
    updateFitPillsUi();
  } else {
    applySmartDefaultFit();
  }
  const setSlider = (key, id, valId, v) => {
    if (!Number.isFinite(v)) return;
    crop[key] = v;
    $(id).value = String(v);
    $(valId).textContent = v.toFixed(2);
  };
  setSlider("brightness", "#brightnessSlider", "#valBrightness", Number(o.brightness));
  setSlider("contrast", "#contrastSlider", "#valContrast", Number(o.contrast));
  setSlider("saturation", "#saturationSlider", "#valSaturation", Number(o.saturation));
  // Turn the saved crop rectangle back into zoom + pan (the inverse of computeCropRect).
  crop.zoom = 1.0;
  crop.offsetX = 0;
  crop.offsetY = 0;
  const base = computeCropRect();
  const cw = Number(o.crop_w);
  if (Number.isFinite(cw) && cw > 0) {
    crop.zoom = Math.min(3, Math.max(1, base.w / cw));
    const w = base.w / crop.zoom;
    const h = base.h / crop.zoom;
    crop.offsetX = Number(o.crop_x) - (1 - w) / 2 || 0;
    crop.offsetY = Number(o.crop_y) - (1 - h) / 2 || 0;
    computeCropRect(); // clamps the pan to what's valid
  }
  $("#zoomSlider").value = String(crop.zoom);
}

function openEditPhotoModal(photo) {
  if (!photo || !canEditActiveFrame()) return;
  resetCropStudio();
  crop.editingPhoto = photo;
  $("#uploadModalTitle").textContent = "Edit & reframe photo";
  $("#uploadTargetsGroup")?.classList.add("hidden");
  $("#pinImmediateLabel")?.classList.add("hidden");
  $("#friendDropDurationGroup")?.classList.add("hidden");
  $("#sensitivePhotoLabel")?.classList.remove("hidden");
  if ($("#sensitivePhotoCheckbox")) $("#sensitivePhotoCheckbox").checked = Boolean(photo.is_sensitive);
  $("#changeImageBtn")?.classList.add("hidden");
  $("#captionInput").value = photo.caption || "";
  setOrientation(photo.orientation || activeFrame()?.orientation || "landscape");
  $("#uploadDropzone").classList.add("hidden");
  $("#cropStudio").classList.remove("hidden");
  $("#submitUploadBtn").disabled = true;
  $("#submitUploadBtn").textContent = "Loading photo...";
  $("#uploadModal").classList.remove("hidden");

  // Start from how this photo was last framed (crop, rotation, tone), not from defaults.
  const savedOpts = api(`/api/frames/${photo.frame_id}/photos/${photo.id}/render-opts`)
    .then((r) => (r && r.saved ? r.render_opts : null))
    .catch(() => null);

  const img = new Image();
  img.crossOrigin = "same-origin";
  img.onload = async () => {
    crop.img = img;
    crop.rotateDeg = 0;
    crop.zoom = 1.0;
    crop.offsetX = 0;
    crop.offsetY = 0;
    $("#zoomSlider").value = "1";
    const o = await savedOpts;
    if (crop.editingPhoto !== photo) return;
    if (o) applySavedRenderOpts(o);
    else {
      rebuildRotatedSource();
      applySmartDefaultFit();
    }
    $("#submitUploadBtn").disabled = false;
    $("#submitUploadBtn").textContent = "Save changes";
    drawCropCanvas();
    renderEinkPreview();
  };
  img.onerror = () => {
    toast("Could not load source photo for editing");
    closeModal("uploadModal");
  };
  const sep = photo.original_url.includes("?") ? "&" : "?";
  img.src = `${photo.original_url}${sep}t=${Date.now()}`;
}

function populateFrameCheckboxes() {
  const editableFrame = (f) => f.user_role === "owner" || f.user_role === "editor" || f.user_role === "admin" || !state.user;
  const defaultTargetId =
    state.activeView === "frame" && state.activeFrameId
      ? state.activeFrameId
      : state.frames.find(editableFrame)?.id || state.frames[0]?.id;
  for (const selector of ["#frameCheckboxes", "#batchFrameCheckboxes"]) {
    const box = $(selector);
    if (!box) continue;
    box.innerHTML = "";
    for (const f of state.frames) {
      if (!editableFrame(f)) continue;
      const lbl = document.createElement("label");
      lbl.className = "frame-check-pill";
      const checked = f.id === defaultTargetId ? "checked" : "";
      lbl.innerHTML = `<input type="checkbox" value="${f.id}" ${checked} /><span></span>`;
      lbl.querySelector("span").textContent = f.name;
      box.appendChild(lbl);
    }
  }
}

function handleSelectedFiles(fileList) {
  const imgs = Array.from(fileList || []).filter((f) => f && f.type.startsWith("image/"));
  if (!imgs.length) {
    toast("Please select JPG, PNG, or WebP images");
    return;
  }
  if (imgs.length === 1 || crop.friendDropTarget) {
    state.batchFiles = [];
    handleSelectedFile(imgs[0]);
    return;
  }
  // Multi-photo batch mode!
  crop.file = null;
  crop.img = null;
  state.batchFiles = imgs;
  $("#uploadDropzone").classList.add("hidden");
  $("#cropStudio").classList.add("hidden");
  $("#batchStudio").classList.remove("hidden");
  $("#batchCountTitle").textContent = `${imgs.length} photos queued`;
  const grid = $("#batchThumbs");
  grid.innerHTML = "";
  imgs.forEach((f) => {
    const card = document.createElement("div");
    card.className = "batch-thumb-card";
    const url = URL.createObjectURL(f);
    card.innerHTML = `<img src="${url}" alt="" /><div class="batch-thumb-name"></div>`;
    card.querySelector(".batch-thumb-name").textContent = f.name.replace(/\.[^.]+$/, "");
    grid.appendChild(card);
  });
  $("#submitUploadBtn").disabled = false;
  $("#submitUploadBtn").textContent = `Upload ${imgs.length} photos`;
}

function setOrientation(orient) {
  const prof = activeDisplayProfile();
  crop.orientation = orient === "portrait" ? "portrait" : "landscape";
  crop.offsetX = 0;
  crop.offsetY = 0;
  $$(".pill-btn").forEach((b) => b.classList.toggle("active", b.dataset.orient === crop.orientation));
  const stage = $("#cropStage");
  stage.classList.toggle("portrait", crop.orientation === "portrait");
  const w = crop.orientation === "portrait" ? prof.height : prof.width;
  const h = crop.orientation === "portrait" ? prof.width : prof.height;
  stage.style.aspectRatio = `${w} / ${h}`;
  const colors = prof.quant_palette.length;
  $("#previewLabel").textContent = `Live ${prof.short_name} Preview`;
  $("#previewDims").textContent = `${w} × ${h} · ${colors} pigment${colors === 1 ? "" : "s"}`;
  if (crop.img) {
    drawCropCanvas();
    scheduleEinkPreview();
  }
}

function handleSelectedFile(file) {
  if (!file || !file.type.startsWith("image/")) {
    toast("Please select a JPG, PNG, or WebP image");
    return;
  }
  const reader = new FileReader();
  reader.onload = () => {
    const img = new Image();
    img.onload = () => {
      crop.file = file;
      crop.editingPhoto = null;
      crop.img = img;
      crop.rotateDeg = 0;
      crop.zoom = 1.0;
      crop.offsetX = 0;
      crop.offsetY = 0;
      $("#zoomSlider").value = "1";
      rebuildRotatedSource();
      applySmartDefaultFit();
      $("#uploadDropzone").classList.add("hidden");
      $("#cropStudio").classList.remove("hidden");
      $("#submitUploadBtn").disabled = false;
      $("#submitUploadBtn").textContent = crop.friendDropTarget
        ? `Send to ${crop.friendDropTarget.frameName}`
        : "Upload to frames";
      drawCropCanvas();
      renderEinkPreview();
    };
    img.src = reader.result;
  };
  reader.readAsDataURL(file);
}

function computeCropRect() {
  const src = crop.rotatedCanvas || crop.img;
  const prof = activeDisplayProfile();
  const targetRatio = crop.orientation === "portrait" ? prof.height / prof.width : prof.width / prof.height;
  const imgRatio = src.width / src.height;

  // Base rectangle in normalized [0..1] rotated image coordinates
  let baseW = 1.0;
  let baseH = 1.0;
  if (crop.fitMode !== "contain") {
    if (imgRatio > targetRatio) {
      baseW = targetRatio / imgRatio;
    } else {
      baseH = imgRatio / targetRatio;
    }
  }

  const w = baseW / crop.zoom;
  const h = baseH / crop.zoom;

  const maxPanX = Math.max(0, (1.0 - w) / 2);
  const maxPanY = Math.max(0, (1.0 - h) / 2);

  crop.offsetX = Math.max(-maxPanX, Math.min(maxPanX, crop.offsetX));
  crop.offsetY = Math.max(-maxPanY, Math.min(maxPanY, crop.offsetY));

  const x = (1.0 - w) / 2 + crop.offsetX;
  const y = (1.0 - h) / 2 + crop.offsetY;
  return { x, y, w, h };
}

function drawFittedToCanvas(ctx, dstW, dstH, filterStr = "none") {
  const src = crop.rotatedCanvas || crop.img;
  if (!src) return;
  const r = computeCropRect();
  const sx = r.x * src.width;
  const sy = r.y * src.height;
  const sw = r.w * src.width;
  const sh = r.h * src.height;

  ctx.filter = "none";
  if (crop.fitMode === "contain") {
    ctx.fillStyle = crop.matteColor === "black" ? "#141414" : "#f2f0ea";
    ctx.fillRect(0, 0, dstW, dstH);
    const scale = Math.min(dstW / sw, dstH / sh);
    const dw = Math.max(1, Math.round(sw * scale));
    const dh = Math.max(1, Math.round(sh * scale));
    const dx = Math.round((dstW - dw) / 2);
    const dy = Math.round((dstH - dh) / 2);
    ctx.filter = filterStr;
    ctx.drawImage(src, sx, sy, sw, sh, dx, dy, dw, dh);
  } else {
    ctx.clearRect(0, 0, dstW, dstH);
    ctx.filter = filterStr;
    ctx.drawImage(src, sx, sy, sw, sh, 0, 0, dstW, dstH);
  }
  ctx.filter = "none";
}

function drawCropCanvas() {
  if (!crop.img) return;
  const prof = activeDisplayProfile();
  const canvas = $("#cropCanvas");
  const isPort = crop.orientation === "portrait";
  const maxDim = 800;
  const rawW = isPort ? prof.height : prof.width;
  const rawH = isPort ? prof.width : prof.height;
  const scale = Math.min(1, maxDim / Math.max(rawW, rawH));
  canvas.width = Math.round(rawW * scale);
  canvas.height = Math.round(rawH * scale);

  const ctx = canvas.getContext("2d");
  drawFittedToCanvas(ctx, canvas.width, canvas.height, "none");
}

function scheduleEinkPreview() {
  clearTimeout(crop.previewTimer);
  crop.previewTimer = setTimeout(renderEinkPreview, 40);
}

const SRGB_TO_LINEAR_LUT = (() => {
  const t = new Float32Array(256);
  for (let i = 0; i < 256; i++) {
    const c = i / 255;
    t[i] = c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
  }
  return t;
})();

// Linear-light RGB -> OKLab (perceptual). Mirrors imaging.rs linear_to_oklab.
function linearToOklab(r, g, b) {
  const l = Math.cbrt(Math.max(0, 0.41222147 * r + 0.53633255 * g + 0.051445995 * b));
  const m = Math.cbrt(Math.max(0, 0.2119035 * r + 0.6806995 * g + 0.10739696 * b));
  const s = Math.cbrt(Math.max(0, 0.08830246 * r + 0.28171885 * g + 0.6299787 * b));
  return [
    0.21045426 * l + 0.7936178 * m - 0.004072047 * s,
    1.9779985 * l - 2.4285922 * m + 0.4505937 * s,
    0.025904037 * l + 0.78277177 * m - 0.80867577 * s,
  ];
}

function renderEinkPreview() {
  if (!crop.img) return;
  const prof = activeDisplayProfile();
  const quantPal = prof.quant_palette || QUANT_PALETTE;
  const prevPal = prof.preview_palette || PREVIEW_PALETTE;
  const isPort = crop.orientation === "portrait";
  const rawW = isPort ? prof.height : prof.width;
  const rawH = isPort ? prof.width : prof.height;
  const scale = Math.min(0.5, 400 / Math.max(rawW, rawH));
  const pw = Math.max(120, Math.round(rawW * scale));
  const ph = Math.max(120, Math.round(rawH * scale));

  const canvas = $("#einkPreviewCanvas");
  canvas.width = pw;
  canvas.height = ph;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });

  const sat = prof.supports_color ? crop.saturation : 0;
  drawFittedToCanvas(
    ctx,
    pw,
    ph,
    `brightness(${crop.brightness}) contrast(${crop.contrast}) saturate(${sat})`
  );

  const imgData = ctx.getImageData(0, 0, pw, ph);
  const d = imgData.data;
  // Same algorithm as the server (imaging.rs dither_for_profile): OKLab nearest-ink
  // matching, sRGB-space error diffusion, serpentine scan.
  const lut = SRGB_TO_LINEAR_LUT;
  const buf = new Float32Array(pw * ph * 3);
  for (let i = 0, j = 0; i < d.length; i += 4, j += 3) {
    buf[j] = d[i] / 255;
    buf[j + 1] = d[i + 1] / 255;
    buf[j + 2] = d[i + 2] / 255;
  }
  const palSrgb = quantPal.map((c) => [c[0] / 255, c[1] / 255, c[2] / 255]);
  const palLab = quantPal.map((c) => linearToOklab(lut[c[0]], lut[c[1]], lut[c[2]]));
  const clamp01 = (v) => (v < 0 ? 0 : v > 1 ? 1 : v);
  const toLin = (v) => lut[Math.round(clamp01(v) * 255)];
  const clampErr = (v) => (v < -0.5 ? -0.5 : v > 1.5 ? 1.5 : v);

  for (let y = 0; y < ph; y++) {
    const forward = y % 2 === 0;
    const dir = forward ? 1 : -1;
    for (let step = 0; step < pw; step++) {
      const x = forward ? step : pw - 1 - step;
      const idx = (y * pw + x) * 3;
      const r0 = buf[idx];
      const g0 = buf[idx + 1];
      const b0 = buf[idx + 2];
      const lab = linearToOklab(toLin(r0), toLin(g0), toLin(b0));

      let best = 0;
      let bestDist = Infinity;
      for (let p = 0; p < palLab.length; p++) {
        const dl = lab[0] - palLab[p][0];
        const da = lab[1] - palLab[p][1];
        const db = lab[2] - palLab[p][2];
        const dist = dl * dl + da * da + db * db;
        if (dist < bestDist) {
          bestDist = dist;
          best = p;
        }
      }

      const er = r0 - palSrgb[best][0];
      const eg = g0 - palSrgb[best][1];
      const eb = b0 - palSrgb[best][2];

      const px = (y * pw + x) * 4;
      d[px] = prevPal[best][0];
      d[px + 1] = prevPal[best][1];
      d[px + 2] = prevPal[best][2];
      d[px + 3] = 255;

      const diffuse = (dx, dy, w) => {
        const nx = x + dx * dir;
        const ny = y + dy;
        if (nx < 0 || nx >= pw || ny >= ph) return;
        const ni = (ny * pw + nx) * 3;
        buf[ni] = clampErr(buf[ni] + er * w);
        buf[ni + 1] = clampErr(buf[ni + 1] + eg * w);
        buf[ni + 2] = clampErr(buf[ni + 2] + eb * w);
      };

      diffuse(1, 0, 7 / 16);
      diffuse(-1, 1, 3 / 16);
      diffuse(0, 1, 5 / 16);
      diffuse(1, 1, 1 / 16);
    }
  }
  ctx.putImageData(imgData, 0, 0);
}

async function submitBatchUpload() {
  const selectedIds = $$("#batchFrameCheckboxes input:checked").map((el) => el.value);
  if (!selectedIds.length) {
    toast("Pick at least one frame album");
    return;
  }

  const files = state.batchFiles;
  const orient = $("#batchOrientation").value;
  const batchFitRaw = $("#batchFitMode")?.value || "auto";
  const batchFitMode = batchFitRaw.startsWith("contain") ? "contain" : batchFitRaw;
  const batchMatte = batchFitRaw === "contain_black" ? "black" : "white";
  const btn = $("#submitUploadBtn");
  btn.disabled = true;
  $("#batchProgressWrap").classList.remove("hidden");

  let done = 0;
  const total = files.length;
  try {
    // Work through a copy; each photo that uploads leaves the queue, so pressing Upload
    // again after a failure only sends the ones that haven't gone yet (no duplicates).
    for (const file of [...files]) {
      $("#batchProgressLabel").textContent = `Dithering & uploading ${done + 1} of ${total}...`;
      const pct = Math.round((done / total) * 100);
      $("#batchProgressPct").textContent = `${pct}%`;
      $("#batchProgressFill").style.width = `${pct}%`;

      const form = new FormData();
      form.append("file", file);
      form.append("frame_ids", selectedIds.join(","));
      form.append("caption", file.name.replace(/\.[^.]+$/, "").replace(/[_-]+/g, " ").slice(0, 100));
      form.append("orientation", orient);
      form.append("rotate_deg", "0");
      form.append("fit_mode", batchFitMode);
      form.append("matte_color", batchMatte);
      form.append("crop_x", "0");
      form.append("crop_y", "0");
      form.append("crop_w", "1");
      form.append("crop_h", "1");
      form.append("brightness", "1.0");
      form.append("contrast", String(DEFAULT_CONTRAST));
      form.append("saturation", String(DEFAULT_SATURATION));
      form.append("pin_immediately", "false");
      form.append("is_sensitive", $("#batchSensitiveCheckbox")?.checked ? "true" : "false");
      // The server allows about 30 uploads a minute; on "too many", wait and carry on.
      for (let attempt = 0; ; attempt++) {
        try {
          await api("/api/photos/upload", { method: "POST", body: form });
          break;
        } catch (err) {
          if (err.status !== 429 || attempt >= 3) throw err;
          const waitS = Math.min(90, err.retryAfter || 60);
          for (let left = waitS; left > 0; left--) {
            $("#batchProgressLabel").textContent = `Pausing for the server — continuing in ${left}s (${done} of ${total} done)`;
            await new Promise((r) => setTimeout(r, 1000));
          }
        }
      }
      done++;
      const idx = state.batchFiles.indexOf(file);
      if (idx >= 0) state.batchFiles.splice(idx, 1);
    }
    $("#batchProgressPct").textContent = "100%";
    $("#batchProgressFill").style.width = "100%";
    closeModal("uploadModal");
    toast(`Uploaded ${done} photos to ${selectedIds.length} frame${selectedIds.length > 1 ? "s" : ""}`);
    await loadFrames(true);
  } catch (err) {
    toast(`Stopped at ${done}/${total}: ${err.message}. Press Upload again to send the rest.`);
  } finally {
    btn.disabled = false;
    btn.textContent = "Upload to frames";
  }
}

async function submitUpload() {
  if (crop.editingPhoto) {
    if (!crop.img) return;
    const p = crop.editingPhoto;
    const btn = $("#submitUploadBtn");
    btn.disabled = true;
    btn.textContent = "Re-dithering...";
    try {
      const r = computeCropRect();
      await api(`/api/frames/${p.frame_id}/photos/${p.id}`, {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          caption: $("#captionInput").value.trim(),
          orientation: crop.orientation,
          rotate_deg: crop.rotateDeg,
          fit_mode: crop.fitMode,
          matte_color: crop.matteColor,
          crop_x: Number(r.x.toFixed(6)),
          crop_y: Number(r.y.toFixed(6)),
          crop_w: Number(r.w.toFixed(6)),
          crop_h: Number(r.h.toFixed(6)),
          brightness: Number(crop.brightness.toFixed(2)),
          contrast: Number(crop.contrast.toFixed(2)),
          saturation: Number(crop.saturation.toFixed(2)),
          is_sensitive: Boolean($("#sensitivePhotoCheckbox")?.checked),
        }),
      });
      closeModal("uploadModal");
      toast("Photo updated & re-dithered for e-ink!");
      await loadPhotos(state.activeFrameId);
    } catch (err) {
      toast(err.message);
    } finally {
      btn.disabled = false;
      btn.textContent = "Save changes";
    }
    return;
  }

  if (crop.friendDropTarget) {
    if (!crop.file || !crop.img) return;
    const target = crop.friendDropTarget;
    const btn = $("#submitUploadBtn");
    btn.disabled = true;
    btn.textContent = "Sending photo...";
    try {
      const r = computeCropRect();
      const form = new FormData();
      form.append("file", crop.file);
      form.append("caption", $("#captionInput").value.trim());
      form.append("duration_hours", $("#friendDropDuration")?.value || "24");
      if (target.allowNsfw && $("#sensitivePhotoCheckbox")?.checked) form.append("is_sensitive", "true");
      form.append("orientation", crop.orientation);
      form.append("rotate_deg", String(crop.rotateDeg));
      form.append("fit_mode", crop.fitMode);
      form.append("matte_color", crop.matteColor);
      form.append("crop_x", r.x.toFixed(6));
      form.append("crop_y", r.y.toFixed(6));
      form.append("crop_w", r.w.toFixed(6));
      form.append("crop_h", r.h.toFixed(6));
      form.append("brightness", crop.brightness.toFixed(2));
      form.append("contrast", crop.contrast.toFixed(2));
      form.append("saturation", crop.saturation.toFixed(2));

      const res = await api(`/api/frames/${target.frameId}/friend-drop`, { method: "POST", body: form });
      closeModal("uploadModal");
      const status = res.drop?.approval_status;
      toast(
        status === "approved"
          ? `Sent to ${target.frameName} — it will display briefly!`
          : `Sent to ${target.friendName} for approval!`
      );
    } catch (err) {
      toast(err.message);
    } finally {
      btn.disabled = false;
      btn.textContent = `Send to ${target.frameName}`;
    }
    return;
  }

  // Batch mode stays batch mode even when a retry has only one photo left to send.
  if (state.batchFiles.length > 0 && !$("#batchStudio").classList.contains("hidden")) return submitBatchUpload();
  if (!crop.file || !crop.img) return;
  const selectedIds = $$("#frameCheckboxes input:checked").map((el) => el.value);
  if (!selectedIds.length) {
    toast("Pick at least one frame album");
    return;
  }

  const btn = $("#submitUploadBtn");
  btn.disabled = true;
  btn.textContent = "Dithering & uploading...";

  try {
    const r = computeCropRect();
    const form = new FormData();
    form.append("file", crop.file);
    form.append("frame_ids", selectedIds.join(","));
    form.append("caption", $("#captionInput").value.trim());
    form.append("orientation", crop.orientation);
    form.append("rotate_deg", String(crop.rotateDeg));
    form.append("fit_mode", crop.fitMode);
    form.append("matte_color", crop.matteColor);
    form.append("crop_x", r.x.toFixed(6));
    form.append("crop_y", r.y.toFixed(6));
    form.append("crop_w", r.w.toFixed(6));
    form.append("crop_h", r.h.toFixed(6));
    form.append("brightness", crop.brightness.toFixed(2));
    form.append("contrast", crop.contrast.toFixed(2));
    form.append("saturation", crop.saturation.toFixed(2));
    form.append("pin_immediately", $("#pinImmediateCheckbox").checked ? "true" : "false");
    form.append("is_sensitive", $("#sensitivePhotoCheckbox")?.checked ? "true" : "false");

    await api("/api/photos/upload", { method: "POST", body: form });
    closeModal("uploadModal");
    toast(`Uploaded to ${selectedIds.length} frame${selectedIds.length > 1 ? "s" : ""}`);
    await loadFrames(true);
  } catch (err) {
    toast(err.message);
  } finally {
    btn.disabled = false;
    btn.textContent = "Upload to frames";
  }
}

// ---------- Wi-Fi display helpers ----------

// Plain-language signal strength from RSSI (dBm).
function wifiSignal(rssi) {
  if (rssi == null || Number.isNaN(Number(rssi))) return null;
  if (rssi >= -60) return { bars: 3, label: "Strong signal" };
  if (rssi >= -72) return { bars: 2, label: "Good signal" };
  return { bars: 1, label: "Weak signal" };
}

// Wi-Fi glyph with 1–3 lit arcs.
function wifiIcon(bars = 3) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("class", "wifi-ic");
  svg.setAttribute("aria-hidden", "true");
  ["M12 19h.01", "M8.6 15.4a4.8 4.8 0 0 1 6.8 0", "M5.2 12a9.6 9.6 0 0 1 13.6 0", "M1.8 8.6a14.4 14.4 0 0 1 20.4 0"].forEach((d, i) => {
    const p = document.createElementNS(ns, "path");
    p.setAttribute("d", d);
    if (i > bars) p.setAttribute("class", "off");
    svg.appendChild(p);
  });
  return svg;
}

function lockIcon() {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("class", "lock-ic");
  svg.setAttribute("aria-label", "Password protected");
  const body = document.createElementNS(ns, "rect");
  Object.entries({ x: 5, y: 11, width: 14, height: 10, rx: 2 }).forEach(([k, v]) => body.setAttribute(k, v));
  const shackle = document.createElementNS(ns, "path");
  shackle.setAttribute("d", "M8 11V8a4 4 0 0 1 8 0v3");
  svg.append(body, shackle);
  return svg;
}

// "Saved on the frame" panel in Settings: the networks the board itself reported at
// its last check-in (names only; passwords never leave the frame).
function renderOnFrameWifi(frame, onFrame, serverNets = []) {
  const list = $("#onFrameWifiList");
  const note = $("#onFrameWifiNote");
  const when = $("#onFrameWifiWhen");
  if (!list || !note || !when) return;
  list.textContent = "";
  when.textContent = "";
  note.classList.remove("pending");
  const ssids = Array.isArray(onFrame?.ssids) ? onFrame.ssids : [];
  if (!onFrame?.reported_at) {
    note.textContent = frame.last_seen_at
      ? "The frame will list its saved networks here after its next check-in."
      : "Once the frame checks in, the networks saved on it will show up here.";
    return;
  }
  const ago = (Date.now() - Date.parse(onFrame.reported_at)) / 1000;
  when.textContent = Number.isFinite(ago) ? `Updated ${fmtSpan(ago)} ago` : "";
  if (!ssids.length) {
    note.textContent = "No networks saved yet. Add one below, or set the frame up over USB.";
    return;
  }
  const signal = wifiSignal(onFrame.rssi);
  ssids.forEach((ssid) => {
    const connected = ssid === onFrame.connected;
    const li = document.createElement("li");
    li.className = `onframe-wifi-item${connected ? " is-connected" : ""}`;
    li.appendChild(wifiIcon(connected && signal ? signal.bars : 3));
    const name = document.createElement("span");
    name.className = "onframe-wifi-name";
    name.textContent = ssid;
    const tag = document.createElement("span");
    tag.className = `onframe-wifi-tag${connected ? " ok" : ""}`;
    tag.textContent = connected ? (signal ? `Connected · ${signal.label}` : "Connected") : "Saved";
    li.append(name, tag);
    list.appendChild(li);
  });
  const wanted = serverNets.map((n) => n.ssid);
  const pending = wanted.length > 0 && wanted.join("\n") !== ssids.join("\n");
  note.classList.toggle("pending", pending);
  note.textContent = pending
    ? "Your latest changes reach the frame at its next check-in."
    : "Passwords stay on the frame and are never shown here.";
}

// ---------- USB Flash & Web Serial Provisioning ----------

// Board health checklist shown right after the board answers a ping, so it's obvious
// the frame is connected, healthy and ready for the next step.
function renderUsbHealth(reply, boardLabel) {
  const ul = $("#usbHealth");
  if (!ul) return;
  ul.textContent = "";
  if (!reply) {
    ul.classList.add("hidden");
    return;
  }
  const items = [];
  items.push({ s: "ok", t: `Connected: ${boardLabel}` });
  const latest = activeFrame()?.latest_firmware_version;
  if (reply.version) {
    const outdated = latest && reply.version !== latest;
    items.push({
      s: outdated ? "warn" : "ok",
      t: `FrameHub firmware v${reply.version}`,
      sub: outdated ? `v${latest} is available. It installs by itself at a check-in, or use Step 2 now.` : "Up to date",
    });
  }
  if (reply.pmu_ok === false) {
    items.push({
      s: "bad",
      t: "Power chip isn't responding",
      sub: "Unplug USB-C and the battery connector for 10 seconds, plug the battery back in, then USB-C, and check again.",
    });
  } else if (reply.pmu_ok === true) {
    items.push({ s: "ok", t: "Power chip OK" });
  }
  if (reply.battery_pct != null && reply.battery_pct >= 0) {
    const v = reply.battery_mv ? ` (${(reply.battery_mv / 1000).toFixed(2)} V)` : "";
    items.push({
      s: reply.battery_pct <= 20 && !reply.usb_charging ? "warn" : "ok",
      t: `Battery ${reply.battery_pct}%${v}${reply.usb_charging ? " · charging from USB" : ""}`,
    });
  }
  const savedNames = Array.isArray(reply.wifi_ssids) ? reply.wifi_ssids : [];
  items.push(reply.configured
    ? {
      s: "ok",
      t: `Set up as "${reply.slug}"`,
      sub: savedNames.length
        ? `Saved Wi-Fi: ${savedNames.join(", ")}`
        : "Wi-Fi saved on the board. Use Step 3 to change it.",
    }
    : { s: "warn", t: "Not set up yet", sub: "Enter Wi-Fi in Step 3 and click Save & Sync Frame." });
  if (reply.cached_count != null) {
    const where = reply.storage === "sdcard" ? "microSD card" : "built-in memory";
    items.push({ s: "ok", t: `${reply.cached_count} photo${reply.cached_count === 1 ? "" : "s"} saved on the ${where}` });
  }
  const icon = { ok: "✓", warn: "!", bad: "✕" };
  for (const it of items) {
    const li = document.createElement("li");
    li.className = it.s;
    const ic = document.createElement("span");
    ic.className = "ic";
    ic.textContent = icon[it.s];
    const body = document.createElement("span");
    body.textContent = it.t;
    if (it.sub) {
      const sub = document.createElement("span");
      sub.className = "sub";
      sub.textContent = it.sub;
      body.appendChild(sub);
    }
    li.append(ic, body);
    ul.appendChild(li);
  }
  ul.classList.remove("hidden");
}

// Download the whole USB session log as text for troubleshooting. Wi-Fi network
// names and IP addresses are masked; the firmware never prints passwords or tokens.
function downloadUsbLog() {
  const raw = $("#serialConsole")?.textContent || "";
  const masked = raw
    .replace(/(Trying|Connected to|Failed|Skipping) '[^']*'/g, "$1 '<wifi network>'")
    .replace(/\b(?:\d{1,3}\.){3}\d{1,3}\b/g, "<ip>");
  const f = activeFrame();
  const header = [
    "FrameHub USB setup log",
    `Saved: ${new Date().toISOString()}`,
    `Frame: ${f ? `${f.name} (${f.slug})` : "none selected"}`,
    `Board selection: ${$("#flashBoardSelect")?.value || "?"}`,
    `Browser: ${navigator.userAgent}`,
    "Wi-Fi network names and IP addresses are masked.",
    "----------------------------------------",
  ].join("\n");
  const blob = new Blob([`${header}\n${masked}\n`], { type: "text/plain" });
  const a = document.createElement("a");
  const stamp = new Date().toISOString().slice(0, 19).replace(/[:T]/g, "-");
  a.href = URL.createObjectURL(blob);
  a.download = `framehub-usb-log-${f?.slug || "frame"}-${stamp}.txt`;
  document.body.appendChild(a);
  a.click();
  setTimeout(() => {
    URL.revokeObjectURL(a.href);
    a.remove();
  }, 500);
}

function logSerial(line) {
  const box = $("#serialConsole");
  const ts = new Date().toLocaleTimeString([], { hour12: false });
  box.textContent += `\n[${ts}] ${line}`;
  box.scrollTop = box.scrollHeight;
}

function setUsbStepProgress({ step1 = "active", step2 = "idle", step3 = "idle", badge1 = "", badge2 = "", badge3 = "" } = {}) {
  const states = [
    ["#usbProg1", "#usbStep1", "#usbStep1Num", "#usbStep1Badge", step1, badge1, "1"],
    ["#usbProg2", "#usbStep2", "#usbStep2Num", "#usbStep2Badge", step2, badge2, "2"],
    ["#usbProg3", "#usbStep3", "#usbStep3Num", "#usbStep3Badge", step3, badge3, "3"],
  ];
  for (const [progSel, secSel, numSel, badgeSel, st, badgeText, numLabel] of states) {
    const prog = $(progSel);
    const sec = $(secSel);
    const num = $(numSel);
    const badge = $(badgeSel);
    if (prog) {
      prog.classList.toggle("is-active", st === "active");
      prog.classList.toggle("is-done", st === "done");
    }
    if (sec) {
      sec.classList.toggle("is-done", st === "done");
      sec.classList.toggle("is-muted", st === "done" && secSel === "#usbStep2");
    }
    if (num) num.textContent = st === "done" ? "✓" : numLabel;
    if (badge) {
      if (badgeText) {
        badge.textContent = badgeText;
        badge.classList.remove("hidden");
        badge.classList.toggle("is-done", st === "done");
      } else {
        badge.classList.add("hidden");
      }
    }
  }
}

function setUsbLiveStatus(kind, title, detail) {
  const strip = $("#usbLiveStatus");
  if (!strip) return;
  strip.classList.remove("is-ready", "is-working", "is-needs-flash", "is-error");
  if (kind) strip.classList.add(`is-${kind}`);
  if ($("#usbLiveTitle")) $("#usbLiveTitle").textContent = title;
  if ($("#usbLiveDetail")) $("#usbLiveDetail").textContent = detail;
}

function updateUsbSaveBtnLabel() {
  const btn = $("#usbWriteConfigBtn");
  if (!btn || btn.dataset.busy === "1") return;
  const autoSync = $("#usbAutoSyncCheck")?.checked !== false;
  btn.textContent = autoSync ? "Save & Sync Frame" : "Save Config to Frame";
}

function boardUnplugHint(boardKey) {
  if (boardKey === "inky_feather_s2") {
    return "Tap the small Reset button on the Adafruit Feather once, wait 2 seconds, and try again.";
  }
  return "Unplug USB-C (and the white 2-pin battery plug if attached) for 2 seconds, plug USB-C back in without holding any buttons, and try again.";
}

function espSlipFrame(op, payload) {
  const header = new Uint8Array(8 + payload.length);
  const dv = new DataView(header.buffer);
  header[0] = 0x00;
  header[1] = op;
  dv.setUint16(2, payload.length, true);
  dv.setUint32(4, 0, true);
  header.set(payload, 8);
  const out = [0xC0];
  for (let i = 0; i < header.length; i++) {
    const b = header[i];
    if (b === 0xC0) out.push(0xDB, 0xDC);
    else if (b === 0xDB) out.push(0xDB, 0xDD);
    else out.push(b);
  }
  out.push(0xC0);
  return new Uint8Array(out);
}

function espWriteRegPacket(addr, value) {
  const p = new Uint8Array(16);
  const dv = new DataView(p.buffer);
  dv.setUint32(0, addr >>> 0, true);
  dv.setUint32(4, value >>> 0, true);
  dv.setUint32(8, 0xFFFFFFFF, true);
  dv.setUint32(12, 0, true);
  return espSlipFrame(0x09, p);
}

function containsBytes(haystack, needle) {
  outer: for (let i = 0; i <= haystack.length - needle.length; i++) {
    for (let j = 0; j < needle.length; j++) {
      if (haystack[i + j] !== needle[j]) continue outer;
    }
    return true;
  }
  return false;
}

// Wait up to `ms` for the next serial chunk without losing data. A read() that hasn't
// finished stays pending on the reader and is reused by the next call; abandoning it
// would silently drop whatever bytes it later receives (e.g. a slow command's reply).
async function readChunk(reader, ms) {
  if (!reader.__pending) reader.__pending = reader.read();
  const res = await Promise.race([
    reader.__pending,
    new Promise((r) => setTimeout(() => r({ timeout: true }), ms)),
  ]);
  if (!res.timeout) reader.__pending = null;
  return res;
}

async function probeAndWatchdogResetRom(reader, writer, boardKey, usbInfo) {
  const syncPayload = new Uint8Array(36);
  syncPayload.set([0x07, 0x07, 0x12, 0x20], 0);
  syncPayload.fill(0x55, 4);
  const syncPkt = espSlipFrame(0x08, syncPayload);

  const rx = [];
  let inRom = false;
  for (let attempt = 0; attempt < 2 && !inRom; attempt++) {
    await writer.write(syncPkt);
    const until = Date.now() + 380;
    while (Date.now() < until) {
      const res = await readChunk(reader, 140);
      if (res.timeout) continue;
      if (res.done) break;
      for (const b of res.value) rx.push(b);
      if (containsBytes(rx, [0xC0, 0x01, 0x08])) {
        inRom = true;
        break;
      }
    }
  }
  if (!inRom) return false;

  logSerial("Detected ESP32 ROM flash bootloader — sending automatic watchdog reboot...");
  const isS2 = usbInfo?.usbProductId === 0x0002 || boardKey === "inky_feather_s2";
  const wprotect = isS2 ? 0x3F4080AC : 0x600080B0;
  const wdtCfg1  = isS2 ? 0x3F408098 : 0x6000809C;
  const wdtCfg0  = isS2 ? 0x3F408094 : 0x60008098;

  const packets = [
    espWriteRegPacket(wprotect, 0x50D83AA1),
    espWriteRegPacket(wdtCfg1, 2000),
    espWriteRegPacket(wdtCfg0, 0xD0000102),
    espWriteRegPacket(wprotect, 0),
  ];
  for (const pkt of packets) {
    await writer.write(pkt);
    await new Promise((r) => setTimeout(r, 35));
  }
  return true;
}

async function waitForReenumeratedPort(prevInfo, timeoutMs = 4500) {
  if (!navigator.serial?.getPorts) return null;
  await new Promise((r) => setTimeout(r, 1200));
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const ports = await navigator.serial.getPorts();
      const match = ports.find((p) => {
        const info = p.getInfo ? p.getInfo() : {};
        if (prevInfo?.usbVendorId && info.usbVendorId) {
          return info.usbVendorId === prevInfo.usbVendorId;
        }
        return true;
      });
      if (match) {
        try {
          await match.open({ baudRate: 115200 });
          return match;
        } catch (_) {
          // Port may still be re-enumerating; keep polling
        }
      }
    } catch (_) {}
    await new Promise((r) => setTimeout(r, 350));
  }
  return null;
}

async function readUntilJsonOrReady(reader, decoder, stateRef, { stopOnReady = false, waitMs = 2500 } = {}) {
  const deadline = Date.now() + waitMs;
  let sawReady = false;
  let sawDownload = false;
  let sawBoot = false;
  let jsonReply = null;
  while (Date.now() < deadline) {
    const res = await readChunk(reader, 220);
    if (res.timeout) continue;
    if (res.done) break;
    stateRef.buf += decoder.decode(res.value, { stream: true });
    const lines = stateRef.buf.split("\n");
    stateRef.buf = lines.pop() || "";
    for (const rawLine of lines) {
      const line = rawLine.trim();
      if (!line) continue;
      logSerial(line);
      if (line.startsWith("ESP-ROM") || line.startsWith("rst:") || line.startsWith("[pmu]") || line.startsWith("[fs]")) sawBoot = true;
      if (line.includes("waiting for download") || line.includes("DOWNLOAD(USB")) {
        sawDownload = true;
      }
      if (line.startsWith("{") && line.endsWith("}")) {
        try {
          const parsed = JSON.parse(line);
          if (parsed.event === "ready") {
            sawReady = true;
            if (stopOnReady) return { sawReady, sawDownload, sawBoot, jsonReply };
          }
          if ("ok" in parsed) {
            jsonReply = parsed;
            return { sawReady, sawDownload, sawBoot, jsonReply };
          }
        } catch (_) {}
      }
    }
    if (sawDownload && stopOnReady) return { sawReady, sawDownload, sawBoot, jsonReply };
  }
  return { sawReady, sawDownload, sawBoot, jsonReply };
}

async function closeSerialSession(session) {
  if (!session) return;
  try { if (session.reader) { await session.reader.cancel(); session.reader.releaseLock(); } } catch (_) {}
  try { if (session.writer) { session.writer.releaseLock(); } } catch (_) {}
  try { if (session.port) { await session.port.close(); } } catch (_) {}
}

async function openFrameSerialSession(boardKey, { allowRebootRecovery = true } = {}) {
  const port = await navigator.serial.requestPort();
  const info = port.getInfo ? port.getInfo() : {};
  await port.open({ baudRate: 115200 });
  logSerial("Connected to USB serial port (115200 baud).");

  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  let session = {
    port,
    info,
    writer: port.writable.getWriter(),
    reader: port.readable.getReader(),
    encoder,
    decoder,
    bufState: { buf: "" },
    rebootedFromRom: false,
  };

  // Opening native USB-Serial/JTAG on Linux/macOS resets the ESP32-S3 (~600ms to ready).
  let boot = await readUntilJsonOrReady(session.reader, decoder, session.bufState, {
    stopOnReady: true,
    waitMs: 1300,
  });
  // Some boards take ~5 s to say "ready" after a reset, and a command sent before then is
  // answered too late. If it's visibly booting, wait for it (returns as soon as it's ready).
  if (boot.sawBoot && !boot.sawReady && !boot.sawDownload) {
    setUsbLiveStatus("working", "Frame is starting up…", "This can take a few seconds.");
    boot = await readUntilJsonOrReady(session.reader, decoder, session.bufState, {
      stopOnReady: true,
      waitMs: 6500,
    });
  }

  if (boot.sawDownload && allowRebootRecovery) {
    setUsbLiveStatus("working", "Exiting flash mode automatically...", "Your board was still in flash bootloader mode — rebooting it into FrameHub now.");
    const didReset = await probeAndWatchdogResetRom(session.reader, session.writer, boardKey, info);
    await closeSerialSession(session);
    if (didReset) {
      const nextPort = await waitForReenumeratedPort(info);
      if (!nextPort) return { needsReselectAfterReboot: true, info };
      session = {
        port: nextPort,
        info: nextPort.getInfo ? nextPort.getInfo() : info,
        writer: nextPort.writable.getWriter(),
        reader: nextPort.readable.getReader(),
        encoder,
        decoder,
        bufState: { buf: "" },
        rebootedFromRom: true,
      };
      await readUntilJsonOrReady(session.reader, decoder, session.bufState, {
        stopOnReady: true,
        waitMs: 1800,
      });
    }
  }
  return session;
}

async function sendOnSession(session, payloadObj, waitMs = 6000, { boardKey = "photopainter_73", allowRebootRecovery = true } = {}) {
  const msg = JSON.stringify(payloadObj) + "\n";
  await session.writer.write(session.encoder.encode(msg));
  logSerial(`Sent command: ${payloadObj.cmd}`);

  // Long-running commands get one full wait and are never re-sent (a resend would
  // leave a stray reply in the buffer for the next command).
  const longCmd = payloadObj.cmd === "sync" || payloadObj.cmd === "scan";
  const firstWait = Math.min(waitMs, longCmd ? waitMs : 2400);
  let res = await readUntilJsonOrReady(session.reader, session.decoder, session.bufState, { waitMs: firstWait });
  if (res.jsonReply) return { reply: res.jsonReply, session };

  // One clean retry in case board finished booting right after the first write
  if (!longCmd) {
    await session.writer.write(session.encoder.encode(msg));
    logSerial(`Retrying command: ${payloadObj.cmd}`);
    res = await readUntilJsonOrReady(session.reader, session.decoder, session.bufState, {
      waitMs: Math.max(2200, waitMs - firstWait),
    });
    if (res.jsonReply) return { reply: res.jsonReply, session };
  }

  // Still silent? Probe if chip is sitting in ROM download mode (common right after esp-web-tools flash)
  if (allowRebootRecovery && payloadObj.cmd !== "sync") {
    const didReset = await probeAndWatchdogResetRom(session.reader, session.writer, boardKey, session.info);
    if (didReset) {
      setUsbLiveStatus("working", "Board was in flash mode — rebooting automatically...", "Waiting ~2 seconds for FrameHub firmware to start...");
      const prevInfo = session.info;
      await closeSerialSession(session);
      const nextPort = await waitForReenumeratedPort(prevInfo);
      if (!nextPort) {
        return { reply: null, session: null, needsReselectAfterReboot: true };
      }
      const nextSession = {
        port: nextPort,
        info: nextPort.getInfo ? nextPort.getInfo() : prevInfo,
        writer: nextPort.writable.getWriter(),
        reader: nextPort.readable.getReader(),
        encoder: session.encoder,
        decoder: session.decoder,
        bufState: { buf: "" },
        rebootedFromRom: true,
      };
      await readUntilJsonOrReady(nextSession.reader, nextSession.decoder, nextSession.bufState, {
        stopOnReady: true,
        waitMs: 1800,
      });
      await nextSession.writer.write(nextSession.encoder.encode(msg));
      logSerial(`Re-sent command after automatic reboot: ${payloadObj.cmd}`);
      const retryRes = await readUntilJsonOrReady(nextSession.reader, nextSession.decoder, nextSession.bufState, {
        waitMs: 3500,
      });
      return { reply: retryRes.jsonReply, session: nextSession, rebootedFromRom: true };
    }
  }

  return { reply: null, session };
}

async function refreshFlashBoardStatus() {
  const board = $("#flashBoardSelect")?.value || "photopainter_73";
  const btn = $("#espInstallBtn");
  if (btn) btn.setAttribute("manifest", `/api/firmware/manifest.json?board=${encodeURIComponent(board)}`);
  $("#inkyWiringBox")?.classList.toggle("hidden", board !== "inky_feather_s2");
  if ($("#usbBootHelpText")) {
    $("#usbBootHelpText").innerHTML = board === "inky_feather_s2"
      ? "On the Adafruit ESP32-S2 Feather, hold <strong>BOOT</strong>, tap <strong>Reset</strong>, release BOOT, and click Install again."
      : "On the Waveshare PhotoPainter, unplug USB-C and disconnect the small white 2-pin battery plug, hold the middle <strong>BOOT</strong> button while plugging USB-C back in, release BOOT, and click Install again.";
  }
  try {
    const fw = await api(`/api/firmware/status?board=${encodeURIComponent(board)}`);
    if (fw.available) {
      $("#fwStatusText").textContent = `Compiled v${fw.version} ready (${Math.round(fw.firmware_bytes / 1024)} KB, ${fw.chip_family}) — ${fw.board}`;
      $("#espFlashTriggerBtn").disabled = false;
    } else {
      $("#fwStatusText").textContent = `Firmware binary not built yet (missing: ${fw.missing.join(", ")}).`;
      $("#espFlashTriggerBtn").disabled = true;
    }
  } catch (err) {
    $("#fwStatusText").textContent = `Could not check firmware: ${err.message}`;
  }
}

async function saveFrameBoardSelection(boardKeyOrId) {
  const f = activeFrame();
  if (!f || !isAdminUser() || !boardKeyOrId) return;
  try {
    await api(`/api/frames/${f.id}`, {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ board_id: boardKeyOrId }),
    });
    await loadFrames(true);
  } catch (_) {}
}

function matchBoardFromUsbInfo(info) {
  const vid = info?.usbVendorId;
  const pid = info?.usbProductId;
  if (!vid) return null;
  // Adafruit Industries (0x239A) or Espressif ESP32-S2 ROM bootloader (0x303A:0x0002)
  if (vid === 0x239A || (vid === 0x303A && pid === 0x0002)) {
    return state.boards.find((b) => b.key === "inky_feather_s2") || { key: "inky_feather_s2", board_id: "inky-impression-73-feather-s2", name: "Pimoroni Inky Impression 7.3\" + Adafruit ESP32-S2 Feather" };
  }
  // Espressif ESP32-S3 native USB-JTAG (0x303A:0x1001 / 0x0009) or WCH CH343/CH340 (0x1A86) / CP210x (0x10C4)
  if ((vid === 0x303A && (pid === 0x1001 || pid === 0x0009)) || vid === 0x1A86 || vid === 0x10C4) {
    return state.boards.find((b) => b.key === "photopainter_73") || { key: "photopainter_73", board_id: "waveshare-photopainter-73", name: "Waveshare ESP32-S3-PhotoPainter 7.3\"" };
  }
  // Generic fallback against server-supplied USB VID/PID registry
  for (const b of state.boards) {
    if ((b.usb_product_ids || []).includes(pid) && (b.usb_vendor_ids || []).includes(vid)) return b;
  }
  return null;
}

async function detectUsbBoard() {
  if (!("serial" in navigator)) {
    toast("USB board detection requires Chrome or Edge on localhost/HTTPS");
    return;
  }
  const hint = $("#usbDetectHint");
  const detectBtn = $("#detectUsbBoardBtn");
  if (detectBtn) { detectBtn.disabled = true; detectBtn.textContent = "Checking..."; }
  setUsbLiveStatus("working", "Checking connected board...", "Reading USB ID and pinging FrameHub firmware...");
  let session = null;
  try {
    const currentKey = $("#flashBoardSelect")?.value || "photopainter_73";
    session = await openFrameSerialSession(currentKey, { allowRebootRecovery: true });
    if (session?.needsReselectAfterReboot) {
      setUsbLiveStatus("ready", "Board rebooted out of flash mode!", "Click Check Board once more (or go straight to Step 3 and click Save & Sync Frame).");
      toast("Board rebooted — click once more to continue");
      return;
    }

    const info = session.info || {};
    const vidHex = info.usbVendorId ? `0x${info.usbVendorId.toString(16).toUpperCase().padStart(4, "0")}` : "unknown";
    const pidHex = info.usbProductId ? `0x${info.usbProductId.toString(16).toUpperCase().padStart(4, "0")}` : "unknown";
    logSerial(`USB port selected (VID=${vidHex}, PID=${pidHex}).`);

    let detected = matchBoardFromUsbInfo(info);
    const probeKey = detected?.key || currentKey;
    const pingOutcome = await sendOnSession(session, { cmd: "ping" }, 3200, {
      boardKey: probeKey,
      allowRebootRecovery: true,
    });
    session = pingOutcome.session;

    if (pingOutcome.needsReselectAfterReboot) {
      if (detected) {
        if ($("#flashBoardSelect")) $("#flashBoardSelect").value = detected.key;
        await refreshFlashBoardStatus();
        await saveFrameBoardSelection(detected.board_id);
      }
      setUsbStepProgress({ step1: "done", step2: "done", step3: "active", badge1: detected?.short_name || "Detected", badge2: "Rebooted" });
      setUsbLiveStatus("ready", "Board rebooted out of flash mode!", "Now enter your Wi-Fi in Step 3 and click Save & Sync Frame.");
      toast("Board rebooted — ready for Step 3!");
      return;
    }

    const pingReply = pingOutcome.reply;
    if (pingReply?.board) {
      const match = state.boards.find((b) => b.board_id === pingReply.board || b.key === pingReply.board);
      if (match) detected = match;
    }

    if (detected) {
      if ($("#flashBoardSelect")) $("#flashBoardSelect").value = detected.key;
      await refreshFlashBoardStatus();
      await saveFrameBoardSelection(detected.board_id);
    }

    if (pingReply?.ok) {
      const boardLabel = detected?.short_name || detected?.name || pingReply.board || "FrameHub board";
      const storageLabel = pingReply.storage === "sdcard" ? "microSD" : "internal flash";
      const rebootNote = (session?.rebootedFromRom || pingOutcome.rebootedFromRom) ? " (auto-rebooted from flash mode)" : "";
      const msg = `${boardLabel} running FrameHub v${pingReply.version || "?"} · ${storageLabel}${rebootNote}`;
      logSerial(`Verified: ${msg}`);
      if (hint) { hint.textContent = msg; hint.classList.remove("hidden"); }
      renderUsbHealth(pingReply, boardLabel);
      applyUsbSavedWifi(pingReply.wifi_ssids);
      setUsbStepProgress({
        step1: "done",
        step2: "done",
        step3: "active",
        badge1: boardLabel,
        badge2: `Installed v${pingReply.version || "?"}`,
      });
      setUsbLiveStatus("ready", `Ready for Wi-Fi — ${boardLabel} (v${pingReply.version || "?"})`, `FrameHub firmware is running (${storageLabel}). Enter Wi-Fi below and click Save & Sync Frame.`);
      toast(`Ready: ${boardLabel} (v${pingReply.version || "?"})`);
      $("#wifiSsid1")?.focus();
    } else if (detected) {
      const boardLabel = detected.short_name || detected.name;
      const msg = `Detected ${boardLabel} (USB ${vidHex}:${pidHex}) — FrameHub firmware not running yet.`;
      logSerial(msg);
      if (hint) { hint.textContent = msg; hint.classList.remove("hidden"); }
      setUsbStepProgress({
        step1: "done",
        step2: "active",
        step3: "idle",
        badge1: boardLabel,
        badge2: "Needs install",
      });
      setUsbLiveStatus("needs-flash", `Detected ${boardLabel} — install firmware next`, "Click Install Firmware via USB in Step 2. Once it finishes, move right to Step 3.");
      toast(`Detected ${boardLabel} — run Step 2 to install firmware`);
    } else {
      const msg = `Unknown USB device (${vidHex}:${pidHex}) — pick your board manually above.`;
      logSerial(msg);
      if (hint) { hint.textContent = msg; hint.classList.remove("hidden"); }
      setUsbLiveStatus("needs-flash", "Board not recognized automatically", `USB ${vidHex}:${pidHex}. Pick your board from the dropdown above, then continue to Step 2.`);
      toast("Board not recognized — choose manually from the list");
    }
  } catch (err) {
    if (err?.name !== "NotFoundError") {
      logSerial(`USB detect error: ${err.message}`);
      setUsbLiveStatus("error", "Could not open USB port", `${err.message} Make sure no other tab or app is using this port.`);
      if ($("#usbLogDetails")) $("#usbLogDetails").open = true;
      toast(err.message);
    } else {
      setUsbLiveStatus("", "Plug your frame into USB-C", "Click Check Board below — we'll detect your board and tell you what to do next.");
    }
  } finally {
    await closeSerialSession(session);
    if (detectBtn) { detectBtn.disabled = !("serial" in navigator); detectBtn.textContent = "Check Board"; }
  }
}

// Wi-Fi the board already has saved (from its ping reply). Prefills Step 3 and tells the
// user they don't need to retype passwords: the firmware keeps a saved password when the
// same network is sent with a blank one.
const USB_SSID_IDS = [1, 2, 3];

function refreshUsbPassPlaceholders() {
  const saved = state.usbSavedSsids || [];
  for (const idx of USB_SSID_IDS) {
    const ssidEl = $(`#wifiSsid${idx}`);
    const passEl = $(`#wifiPass${idx}`);
    if (!ssidEl || !passEl) continue;
    if (!passEl.dataset.ph) passEl.dataset.ph = passEl.placeholder;
    const isSaved = saved.includes(ssidEl.value.trim());
    passEl.placeholder = isSaved ? "Saved on frame ✓" : passEl.dataset.ph;
    passEl.classList.toggle("has-saved", isSaved);
  }
}

function applyUsbSavedWifi(ssids) {
  if (!Array.isArray(ssids)) return;
  state.usbSavedSsids = ssids.slice();
  USB_SSID_IDS.forEach((idx, i) => {
    const el = $(`#wifiSsid${idx}`);
    if (!el || el.dataset.userEdited === "1") return;
    if (ssids[i]) el.value = ssids[i];
    else if (i > 0) el.value = "";
  });
  if (ssids.length > 1 && $("#usbMoreOptionsDetails")) $("#usbMoreOptionsDetails").open = true;
  refreshUsbPassPlaceholders();

  const box = $("#usbSavedWifi");
  if (!box) return;
  box.textContent = "";
  if (!ssids.length) {
    box.classList.add("hidden");
    return;
  }
  const ic = document.createElement("span");
  ic.className = "ic";
  ic.textContent = "✓";
  const body = document.createElement("span");
  const lead = document.createElement("strong");
  lead.textContent = ssids.length === 1 ? "This frame already knows your Wi-Fi." : `This frame already knows ${ssids.length} Wi-Fi networks.`;
  const names = document.createElement("span");
  names.className = "names";
  ssids.forEach((n) => {
    const chip = document.createElement("span");
    chip.className = "ssid-chip";
    chip.textContent = n;
    names.appendChild(chip);
  });
  const sub = document.createElement("span");
  sub.className = "sub";
  sub.textContent = "No need to retype the passwords. Leave them blank and click Save & Sync Frame.";
  body.append(lead, names, sub);
  box.append(ic, body);
  box.classList.remove("hidden");
}

// Admins: offer the shared saved networks (Admin -> Wi-Fi) so nobody retypes passwords.
async function renderUsbPresetChips() {
  const wrap = $("#usbPresets");
  const chips = $("#usbPresetChips");
  if (!wrap || !chips) return;
  chips.textContent = "";
  wrap.classList.add("hidden");
  if (!isAdminUser()) return;
  let presets = [];
  try {
    presets = (await api("/api/wifi/presets")).presets || [];
  } catch (_) {
    return;
  }
  if (!presets.length) return;
  for (const p of presets) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "nearby-chip";
    btn.dataset.ssid = p.ssid;
    btn.title = p.label && p.label !== p.ssid ? `${p.label} (${p.ssid})` : p.ssid;
    btn.appendChild(wifiIcon(3));
    const name = document.createElement("span");
    name.className = "nearby-name";
    name.textContent = p.label || p.ssid;
    btn.appendChild(name);
    if (p.has_password) btn.appendChild(lockIcon());
    btn.addEventListener("click", () => pickUsbPreset(p, btn));
    chips.appendChild(btn);
  }
  wrap.classList.remove("hidden");
}

async function pickUsbPreset(preset, btn) {
  let secret;
  try {
    secret = await api(`/api/wifi/presets/${encodeURIComponent(preset.id)}/secret`);
  } catch (err) {
    toast(err.message || "Couldn't load that network");
    return;
  }
  const el = $(`#${state.usbLastSsidInput || "wifiSsid1"}`) || $("#wifiSsid1");
  if (!el) return;
  if (el.id !== "wifiSsid1" && $("#usbMoreOptionsDetails")) $("#usbMoreOptionsDetails").open = true;
  el.value = secret.ssid;
  el.dataset.userEdited = "1";
  const pass = $(`#${el.id.replace("Ssid", "Pass")}`);
  if (pass) pass.value = secret.password || "";
  refreshUsbPassPlaceholders();
  $$("#usbPresetChips .nearby-chip").forEach((c) => c.classList.toggle("selected", c === btn));
  toast(`Using saved network "${preset.label || secret.ssid}"`);
}

function resetUsbWifiHelpers() {
  state.usbSavedSsids = [];
  state.usbLastSsidInput = "wifiSsid1";
  USB_SSID_IDS.forEach((idx) => {
    const el = $(`#wifiSsid${idx}`);
    if (el) delete el.dataset.userEdited;
  });
  $("#usbSavedWifi")?.classList.add("hidden");
  $("#usbNearby")?.classList.add("hidden");
  if ($("#usbNearbyChips")) $("#usbNearbyChips").textContent = "";
  if ($("#usbNearbySsids")) $("#usbNearbySsids").textContent = "";
  refreshUsbPassPlaceholders();
}

function pickNearbySsid(ssid) {
  const el = $(`#${state.usbLastSsidInput || "wifiSsid1"}`) || $("#wifiSsid1");
  if (!el) return;
  if (el.id !== "wifiSsid1" && $("#usbMoreOptionsDetails")) $("#usbMoreOptionsDetails").open = true;
  el.value = ssid;
  el.dataset.userEdited = "1";
  refreshUsbPassPlaceholders();
  const pass = $(`#${el.id.replace("Ssid", "Pass")}`);
  if (pass && !(state.usbSavedSsids || []).includes(ssid)) pass.focus();
  else el.focus();
  $$("#usbNearbyChips .nearby-chip").forEach((c) => c.classList.toggle("selected", c.dataset.ssid === ssid));
}

function renderUsbNearby(networks) {
  const wrap = $("#usbNearby");
  const chips = $("#usbNearbyChips");
  const dl = $("#usbNearbySsids");
  if (!wrap || !chips) return;
  chips.textContent = "";
  if (dl) dl.textContent = "";
  const saved = state.usbSavedSsids || [];
  if (!networks.length) {
    const empty = document.createElement("p");
    empty.className = "usb-nearby-empty";
    empty.textContent = "No networks found. The frame only sees 2.4 GHz Wi-Fi, so 5 GHz-only networks won't appear. Try moving it closer to the router.";
    chips.appendChild(empty);
  }
  networks.forEach((n) => {
    const sig = wifiSignal(n.rssi) || { bars: 1, label: "" };
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "nearby-chip";
    btn.dataset.ssid = n.ssid;
    btn.title = sig.label;
    btn.appendChild(wifiIcon(sig.bars));
    const name = document.createElement("span");
    name.className = "nearby-name";
    name.textContent = n.ssid;
    btn.appendChild(name);
    if (saved.includes(n.ssid)) {
      const tag = document.createElement("span");
      tag.className = "nearby-tag";
      tag.textContent = "Saved";
      btn.appendChild(tag);
    }
    if (n.secure) btn.appendChild(lockIcon());
    btn.addEventListener("click", () => pickNearbySsid(n.ssid));
    chips.appendChild(btn);
    if (dl) {
      const opt = document.createElement("option");
      opt.value = n.ssid;
      dl.appendChild(opt);
    }
  });
  wrap.classList.remove("hidden");
}

async function scanNearbyWifiViaUsb() {
  if (!("serial" in navigator)) return;
  const boardKey = $("#flashBoardSelect")?.value || "photopainter_73";
  const btn = $("#usbScanWifiBtn");
  if (btn) { btn.disabled = true; btn.textContent = "Looking…"; }
  let session = null;
  try {
    session = await openFrameSerialSession(boardKey, { allowRebootRecovery: true });
    if (session?.needsReselectAfterReboot) {
      toast("Board rebooted. Click Find nearby networks once more.");
      return;
    }
    const ping = await sendOnSession(session, { cmd: "ping" }, 3200, { boardKey, allowRebootRecovery: true });
    session = ping.session;
    if (ping.needsReselectAfterReboot) {
      toast("Board rebooted. Click Find nearby networks once more.");
      return;
    }
    if (!ping.reply?.ok) {
      toast("No reply from the frame. Install the firmware in Step 2 first.");
      return;
    }
    if (!Array.isArray(ping.reply.wifi_ssids)) {
      const latest = activeFrame()?.latest_firmware_version;
      toast(`Finding networks needs newer firmware${latest ? ` (v${latest})` : ""}. Install it in Step 2, then try again.`);
      return;
    }
    applyUsbSavedWifi(ping.reply.wifi_ssids);
    setUsbLiveStatus("working", "Looking for nearby Wi-Fi…", "The frame is listening for networks (a few seconds).");
    const res = await sendOnSession(session, { cmd: "scan" }, 9000, { boardKey, allowRebootRecovery: false });
    session = res.session;
    if (!res.reply?.ok) {
      setUsbLiveStatus("error", "Couldn't scan for Wi-Fi", "Type your network name instead, or try again.");
      return;
    }
    const nets = Array.isArray(res.reply.networks) ? res.reply.networks : [];
    renderUsbNearby(nets);
    setUsbLiveStatus(
      "ready",
      nets.length ? `Found ${nets.length} network${nets.length === 1 ? "" : "s"} nearby` : "No Wi-Fi found nearby",
      nets.length ? "Tap yours below, enter its password (unless it's already saved), then click Save & Sync Frame." : "Type your network name instead."
    );
  } catch (err) {
    if (err?.name !== "NotFoundError") {
      logSerial(`USB scan error: ${err.message}`);
      toast(err.message);
    }
  } finally {
    await closeSerialSession(session);
    if (btn) { btn.disabled = !("serial" in navigator); btn.textContent = "Find nearby networks"; }
  }
}

async function openFlashModal() {
  const f = activeFrame();
  if (!f) return;

  const defaultBoard = f.board_key || (f.board_id === "inky-impression-73-feather-s2" ? "inky_feather_s2" : "photopainter_73");
  if ($("#flashBoardSelect")) $("#flashBoardSelect").value = defaultBoard;
  $("#usbDetectHint")?.classList.add("hidden");

  $("#flashFrameTarget").textContent = `Setting up "${f.name}" (${f.slug}) — follow the 3 quick steps below.`;
  const savedUrl = localStorage.getItem("framehub_usb_url");
  $("#usbServerUrl").value = savedUrl || window.location.origin;

  const isVan = f.slug.includes("van") || f.slug.includes("travel") || Boolean(f.allow_open_wifi);
  $("#usbAllowOpenWifi").checked = isVan;
  $("#usbRotate180").checked = false;
  if ($("#usbAutoSyncCheck")) $("#usbAutoSyncCheck").checked = true;
  updateUsbSaveBtnLabel();

  // Pre-fill Wi-Fi SSIDs (never passwords!) from the frame's saved Wi-Fi list or last-used SSID
  const knownNets = Array.isArray(f.wifi_networks) ? f.wifi_networks : [];
  const lastSsid = localStorage.getItem("framehub_last_wifi_ssid") || "";
  if ($("#wifiSsid1") && !$("#wifiSsid1").value) {
    $("#wifiSsid1").value = knownNets[0]?.ssid || lastSsid;
  }
  if ($("#wifiSsid2") && !$("#wifiSsid2").value && knownNets[1]?.ssid) {
    $("#wifiSsid2").value = knownNets[1].ssid;
  }
  if ($("#wifiSsid3") && !$("#wifiSsid3").value && knownNets[2]?.ssid) {
    $("#wifiSsid3").value = knownNets[2].ssid;
  }
  if ($("#usbMoreOptionsDetails")) {
    $("#usbMoreOptionsDetails").open = isVan || knownNets.length > 1;
  }
  if ($("#usbLogDetails")) $("#usbLogDetails").open = false;

  const hasSerial = "serial" in navigator;
  $("#webSerialWarning").classList.toggle("hidden", hasSerial);
  if ($("#detectUsbBoardBtn")) $("#detectUsbBoardBtn").disabled = !hasSerial;
  $("#usbWriteConfigBtn").disabled = !hasSerial;
  $("#usbTestSyncBtn").disabled = !hasSerial;

  setUsbStepProgress({ step1: "active", step2: "idle", step3: "idle", badge2: "Once per new board" });
  setUsbLiveStatus("", "Plug your frame into USB-C", "Click Check Board below — or jump straight to Step 2 if this is a brand-new board.");

  $("#serialConsole").textContent = `Ready to set up "${f.name}" (${f.slug}). Plug in your frame via USB-C.`;
  renderUsbHealth(null);
  resetUsbWifiHelpers();
  renderUsbPresetChips();
  if ($("#usbScanWifiBtn")) $("#usbScanWifiBtn").disabled = !hasSerial;
  $("#flashModal").classList.remove("hidden");
  await refreshFlashBoardStatus();
}

async function writeConfigViaUsb() {
  const f = activeFrame();
  if (!f) return;

  const serverUrl = $("#usbServerUrl").value.trim().replace(/\/+$/, "") || window.location.origin;
  localStorage.setItem("framehub_usb_url", serverUrl);

  const wifi = [];
  for (const idx of [1, 2, 3]) {
    const ssid = $(`#wifiSsid${idx}`).value.trim();
    const pass = $(`#wifiPass${idx}`).value;
    if (ssid) wifi.push({ ssid, pass });
  }
  // The form has 3 fields but the board can hold 5: keep any extra saved networks
  // (sent with a blank password, so the board keeps their passwords).
  (state.usbSavedSsids || []).slice(USB_SSID_IDS.length).forEach((ssid) => {
    if (!wifi.some((w) => w.ssid === ssid)) wifi.push({ ssid, pass: "" });
  });
  if (!wifi.length && !$("#usbAllowOpenWifi").checked) {
    toast("Enter your Wi-Fi network name first (or enable Van open Wi-Fi mode)");
    $("#wifiSsid1")?.focus();
    return;
  }
  if (wifi[0]?.ssid) localStorage.setItem("framehub_last_wifi_ssid", wifi[0].ssid);

  const autoSync = $("#usbAutoSyncCheck")?.checked !== false;
  const boardKey = $("#flashBoardSelect")?.value || "photopainter_73";
  const btn = $("#usbWriteConfigBtn");
  const syncBtn = $("#usbTestSyncBtn");
  if (btn) { btn.disabled = true; btn.dataset.busy = "1"; btn.textContent = "Connecting..."; }
  if (syncBtn) syncBtn.disabled = true;

  setUsbLiveStatus("working", "Connecting to your frame...", "Pick your USB serial port — if the board is still in flash mode, we'll reboot it automatically.");

  let session = null;
  try {
    session = await openFrameSerialSession(boardKey, { allowRebootRecovery: true });
    if (session?.needsReselectAfterReboot) {
      setUsbStepProgress({ step1: "done", step2: "done", step3: "active", badge2: "Rebooted" });
      setUsbLiveStatus("ready", "Board rebooted out of flash mode!", "Click Save & Sync Frame one more time and select the restarted USB port.");
      toast("Board rebooted! Click Save & Sync Frame once more.");
      return;
    }

    if (btn) btn.textContent = "Saving Wi-Fi...";
    setUsbLiveStatus("working", "Saving Wi-Fi & frame settings...", `Writing "${f.name}" credentials to your board...`);

    const cfgOutcome = await sendOnSession(session, {
      cmd: "configure",
      server_url: serverUrl,
      slug: f.slug,
      token: f.token,
      allow_open_wifi: $("#usbAllowOpenWifi").checked,
      rotate_180: $("#usbRotate180").checked,
      wifi,
    }, 5500, { boardKey, allowRebootRecovery: true });
    session = cfgOutcome.session;

    if (cfgOutcome.needsReselectAfterReboot) {
      setUsbStepProgress({ step1: "done", step2: "done", step3: "active", badge2: "Rebooted" });
      setUsbLiveStatus("ready", "Board rebooted out of flash mode!", "Click Save & Sync Frame one more time and pick the restarted USB port.");
      toast("Board rebooted! Click Save & Sync Frame once more.");
      return;
    }

    let reply = cfgOutcome.reply;
    if (!reply?.ok && session) {
      // The save can land even when its reply is missed; check before calling it a failure.
      const check = await sendOnSession(session, { cmd: "ping" }, 6000, { boardKey, allowRebootRecovery: false });
      session = check.session || session;
      const r = check.reply;
      if (r?.ok && r.configured && r.slug === f.slug) {
        logSerial("Settings were saved (confirmed by ping).");
        reply = r;
      }
    }
    if (!reply?.ok) {
      setUsbLiveStatus(
        "error",
        "No reply from FrameHub firmware",
        `If this is a new board, run Step 2 (Install Firmware via USB) first. Already installed? ${boardUnplugHint(boardKey)}`
      );
      if ($("#usbLogDetails")) $("#usbLogDetails").open = true;
      toast("No reply from frame — see instructions above");
      return;
    }

    const selectedBoard = reply.board || boardKey;
    if (selectedBoard) await saveFrameBoardSelection(selectedBoard);
    if (Array.isArray(reply.wifi_ssids)) {
      state.usbSavedSsids = reply.wifi_ssids.slice();
      refreshUsbPassPlaceholders();
    }

    if (!autoSync) {
      setUsbStepProgress({ step1: "done", step2: "done", step3: "done", badge2: "Installed", badge3: "Saved" });
      setUsbLiveStatus("ready", `Saved settings for "${f.name}"!`, "Click Sync Only anytime to pull your first photo right now, or unplug USB to let it sync on its own.");
      toast(`Saved config for "${f.name}"!`);
      return;
    }

    // Seamless one-click sync on the exact same open serial session!
    if (btn) btn.textContent = "Syncing first photo (~25s)...";
    setUsbStepProgress({ step1: "done", step2: "done", step3: "active", badge2: "Installed", badge3: "Syncing..." });
    setUsbLiveStatus("working", "Wi-Fi saved! Downloading & showing your first photo...", "Connecting to Wi-Fi and refreshing the Spectra 6 e-ink display (~25–35 seconds). Keep USB plugged in.");

    const syncOutcome = await sendOnSession(session, { cmd: "sync" }, 55000, {
      boardKey,
      allowRebootRecovery: false,
    });
    session = syncOutcome.session;

    if (syncOutcome.reply?.ok) {
      const count = syncOutcome.reply.cached_count ?? 0;
      setUsbStepProgress({ step1: "done", step2: "done", step3: "done", badge2: "Installed", badge3: `${count} cached` });
      setUsbLiveStatus("ready", `All set! "${f.name}" is live (${count} photo${count === 1 ? "" : "s"} cached)`, "Reconnect the battery plug (if disconnected) and unplug USB whenever you're ready.");
      toast(`All set! ${count} photo${count === 1 ? "" : "s"} synced to "${f.name}"`);
      await loadFrames(true);
    } else {
      setUsbStepProgress({ step1: "done", step2: "done", step3: "active", badge2: "Installed", badge3: "Wi-Fi saved" });
      setUsbLiveStatus("needs-flash", "Settings saved, but Wi-Fi sync didn't finish", "Double-check your 2.4 GHz Wi-Fi password (use Show to verify) or check the technical log below.");
      if ($("#usbLogDetails")) $("#usbLogDetails").open = true;
      toast("Config saved, but sync did not complete — check Wi-Fi password & log");
    }
  } catch (err) {
    if (err?.name !== "NotFoundError") {
      logSerial(`USB error: ${err.message}`);
      setUsbLiveStatus("error", "USB connection failed", `${err.message}`);
      if ($("#usbLogDetails")) $("#usbLogDetails").open = true;
      toast(err.message);
    }
  } finally {
    await closeSerialSession(session);
    if (btn) {
      btn.dataset.busy = "0";
      btn.disabled = !("serial" in navigator);
      updateUsbSaveBtnLabel();
    }
    if (syncBtn) syncBtn.disabled = !("serial" in navigator);
  }
}

async function triggerUsbSync() {
  const boardKey = $("#flashBoardSelect")?.value || "photopainter_73";
  const btn = $("#usbTestSyncBtn");
  const saveBtn = $("#usbWriteConfigBtn");
  if (btn) { btn.disabled = true; btn.textContent = "Syncing (~25s)..."; }
  if (saveBtn) saveBtn.disabled = true;
  logSerial("Requesting immediate Wi-Fi sync & Spectra 6 refresh (may take ~25s)...");
  setUsbLiveStatus("working", "Syncing photos & refreshing e-ink (~25–35s)...", "Connecting to Wi-Fi and updating your display...");

  let session = null;
  try {
    session = await openFrameSerialSession(boardKey, { allowRebootRecovery: true });
    if (session?.needsReselectAfterReboot) {
      setUsbLiveStatus("ready", "Board rebooted out of flash mode!", "Click Sync Only once more to pick the restarted USB port.");
      toast("Board rebooted! Click Sync Only once more.");
      return;
    }
    const outcome = await sendOnSession(session, { cmd: "sync" }, 55000, {
      boardKey,
      allowRebootRecovery: false,
    });
    session = outcome.session;
    if (outcome.reply?.ok) {
      const count = outcome.reply.cached_count ?? 0;
      setUsbStepProgress({ step1: "done", step2: "done", step3: "done", badge2: "Installed", badge3: `${count} cached` });
      setUsbLiveStatus("ready", `Synced! ${count} photo${count === 1 ? "" : "s"} cached on frame`, "Your Spectra 6 display has been refreshed.");
      toast(`Synced! ${count} photos cached on frame`);
      await loadFrames(true);
    } else {
      setUsbLiveStatus("needs-flash", "Sync didn't finish", "Check that your Wi-Fi is 2.4 GHz WPA2 and open the technical USB log below for details.");
      if ($("#usbLogDetails")) $("#usbLogDetails").open = true;
      toast("Sync did not finish — check the USB log below");
    }
  } catch (err) {
    if (err?.name !== "NotFoundError") {
      logSerial(`USB sync error: ${err.message}`);
      setUsbLiveStatus("error", "USB sync failed", err.message);
      if ($("#usbLogDetails")) $("#usbLogDetails").open = true;
      toast(err.message);
    }
  } finally {
    await closeSerialSession(session);
    if (btn) { btn.disabled = !("serial" in navigator); btn.textContent = "Sync Only"; }
    if (saveBtn) saveBtn.disabled = !("serial" in navigator);
  }
}

// ---------- Settings Drawer & New Frame ----------

function createWifiRow(net = {}, onFrameSsids = []) {
  const row = document.createElement("div");
  row.className = "wifi-row";
  if (net.id) row.dataset.id = net.id;
  row.dataset.hasPassword = net.has_password ? "1" : "0";
  const savedOnFrame = Boolean(net.ssid) && onFrameSsids.includes(net.ssid);

  const idxSpan = document.createElement("span");
  idxSpan.className = "wifi-priority";

  const ssidInput = document.createElement("input");
  ssidInput.type = "text";
  ssidInput.className = "wifi-ssid-input";
  ssidInput.maxLength = 64;
  ssidInput.placeholder = "Wi-Fi SSID";
  ssidInput.value = net.ssid || "";

  const passInput = document.createElement("input");
  passInput.type = "password";
  passInput.className = "wifi-pass-input";
  passInput.maxLength = 128;
  passInput.autocomplete = "new-password";
  passInput.placeholder = net.has_password
    ? "•••••••• (saved)"
    : savedOnFrame ? "Saved on the frame" : "Password (optional)";

  const removeBtn = document.createElement("button");
  removeBtn.type = "button";
  removeBtn.className = "wifi-remove-btn";
  removeBtn.title = "Remove network";
  removeBtn.textContent = "×";
  removeBtn.addEventListener("click", () => {
    row.remove();
    renumberWifiRows();
  });

  row.append(idxSpan, ssidInput, passInput, removeBtn);
  return row;
}

// Only push Wi-Fi to the frame when something actually changed.
function wifiFormSignature() {
  const rows = $$("#wifiNetworksList .wifi-row");
  return JSON.stringify({
    ssids: rows.map((r) => r.querySelector(".wifi-ssid-input").value.trim()).filter(Boolean),
    newPassword: rows.some((r) => r.querySelector(".wifi-pass-input").value.length > 0),
    open: $("#setAllowOpenWifi").checked,
  });
}

function renumberWifiRows() {
  const rows = $$("#wifiNetworksList .wifi-row");
  rows.forEach((r, i) => {
    r.querySelector(".wifi-priority").textContent = `#${i + 1}`;
  });
  $("#addWifiRowBtn").disabled = rows.length >= 5;
}

// Share picker: tap "+ Share with someone", pick a person from a searchable list,
// then choose what they can do. No cramped native dropdowns.
const shareState = { peers: [], pickedId: null, role: "viewer" };

function sharePicked() {
  return shareState.peers.find((p) => p.user_id === shareState.pickedId) || null;
}

function setSharePicker(open) {
  const picker = $("#sharePicker");
  if (!picker) return;
  picker.classList.toggle("hidden", !open);
  $("#shareOpenBtn").classList.toggle("hidden", open);
  $("#shareOpenBtn").setAttribute("aria-expanded", open ? "true" : "false");
  shareState.pickedId = null;
  shareState.role = "viewer";
  if ($("#addMemberSensitive")) $("#addMemberSensitive").checked = false;
  if (open) {
    $("#shareSearch").value = "";
    renderSharePicker();
    if (window.matchMedia("(hover: hover)").matches && !$("#shareSearch").classList.contains("hidden")) $("#shareSearch").focus();
  }
}

function renderSharePicker() {
  const picked = sharePicked();
  $("#shareStepPick").classList.toggle("hidden", Boolean(picked));
  $("#shareStepConfirm").classList.toggle("hidden", !picked);
  if (picked) {
    const who = $("#shareWho");
    who.textContent = "";
    const av = makeAvatarEl(picked.name, picked.email, picked.avatar_url);
    av.classList.add("fx-avatar");
    const txt = document.createElement("div");
    txt.className = "share-who-text";
    const nm = document.createElement("div");
    nm.className = "fx-name";
    nm.textContent = picked.name || picked.email;
    const em = document.createElement("div");
    em.className = "fx-sub";
    em.textContent = picked.email || "";
    txt.append(nm, em);
    who.append(av, txt);
    $$(".share-role .seg-btn").forEach((b) => {
      const on = b.dataset.role === shareState.role;
      b.classList.toggle("active", on);
      b.setAttribute("aria-checked", on ? "true" : "false");
    });
    updateMemberShareExplain();
    return;
  }
  const q = ($("#shareSearch").value || "").trim().toLowerCase();
  $("#shareSearch").classList.toggle("hidden", shareState.peers.length < 6);
  const results = $("#shareResults");
  results.textContent = "";
  const shown = shareState.peers.filter((p) => !q || `${p.name} ${p.email}`.toLowerCase().includes(q));
  for (const p of shown) {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "fx-option";
    b.setAttribute("role", "option");
    const av = makeAvatarEl(p.name, p.email, p.avatar_url);
    av.classList.add("fx-avatar");
    const nm = document.createElement("span");
    nm.className = "fx-name";
    nm.textContent = p.name || p.email;
    const chev = document.createElement("span");
    chev.className = "fx-option-act";
    chev.textContent = "Choose";
    b.append(av, nm, chev);
    b.addEventListener("click", () => {
      shareState.pickedId = p.user_id;
      renderSharePicker();
    });
    results.appendChild(b);
  }
  if (!shown.length) {
    const e = document.createElement("p");
    e.className = "fx-empty";
    e.textContent = `No one named "${$("#shareSearch").value.trim()}".`;
    results.appendChild(e);
  }
}

function updateMemberShareExplain() {
  const box = $("#addMemberExplain");
  const sensCb = $("#addMemberSensitive");
  const picked = sharePicked();
  if (!box || !picked) return;
  const lbl = sensName();
  const name = picked.name || picked.email || "This person";
  const canUpload = shareState.role === "editor";
  const allowSens = Boolean(sensCb?.checked);
  const actionTxt = canUpload ? "browse and upload regular photos" : "browse regular photos";
  box.classList.toggle("warn", allowSens);
  box.textContent = allowSens
    ? `Heads up: ${name} will be able to ${actionTxt} AND view your ${lbl} photos on this frame.`
    : `${name} will be able to ${actionTxt} on this frame. They can’t see your ${lbl} photos.`;
}

// Per-friend photo rules: "ask" (follow the frame), "auto" (skip approval), "block".
// Only exceptions are listed, so the section stays small no matter how many friends you have.
const friendRules = { frameId: null, senders: [], pickRule: "auto" };

async function setFriendSenderRule(frameId, userId, rule) {
  await api(`/api/frames/${frameId}/friend-senders/${userId}`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ rule }),
  });
  const s = friendRules.frameId === frameId && friendRules.senders.find((x) => x.user_id === userId);
  if (s) s.rule = rule;
}

function friendRuleMode() {
  return $("#setFriendPhotoMode")?.value || "approve";
}

// In "always allow" mode an always-allow exception means nothing, so only blocks count.
function relevantException(s) {
  return s.rule === "block" || (s.rule === "auto" && friendRuleMode() === "approve");
}

function syncFriendSendersVisibility() {
  const box = $("#friendSendersBox");
  if (!box) return;
  const off = friendRuleMode() === "off";
  box.classList.toggle("hidden", off || !friendRules.senders.length || !isOwnerActiveFrame());
  if (!off) renderFriendRules();
}

function setFriendRulePicker(open) {
  const picker = $("#friendRulePicker");
  if (!picker) return;
  picker.classList.toggle("hidden", !open);
  $("#friendRuleAddBtn").setAttribute("aria-expanded", open ? "true" : "false");
  $("#friendRuleAddBtn").classList.toggle("hidden", open);
  if (open) {
    if (friendRuleMode() === "auto") friendRules.pickRule = "block";
    $("#friendRuleSearch").value = "";
    renderFriendRules();
    if (window.matchMedia("(hover: hover)").matches) $("#friendRuleSearch").focus();
  }
}

function renderFriendRules() {
  const list = $("#friendSendersList");
  if (!list) return;
  const frameId = friendRules.frameId;
  const mode = friendRuleMode();
  const exceptions = friendRules.senders.filter(relevantException);
  const allowed = exceptions.filter((s) => s.rule === "auto").length;
  const blocked = exceptions.length - allowed;
  const modeText = mode === "auto" ? "show their photos right away" : "ask you first";
  $("#friendRuleSummary").textContent = exceptions.length
    ? [allowed && `${allowed} always allowed`, blocked && `${blocked} blocked`].filter(Boolean).join(" · ") + `. Everyone else will ${modeText}.`
    : `None yet. All ${friendRules.senders.length} friend${friendRules.senders.length === 1 ? "" : "s"} will ${modeText}.`;

  list.textContent = "";
  for (const s of exceptions) {
    const row = document.createElement("div");
    row.className = "fx-row";
    const av = makeAvatarEl(s.name, "", s.avatar_url);
    av.classList.add("fx-avatar");
    const nm = document.createElement("span");
    nm.className = "fx-name";
    nm.textContent = s.name;
    const pill = document.createElement("span");
    pill.className = `fx-pill ${s.rule === "block" ? "is-block" : "is-allow"}`;
    pill.textContent = s.rule === "block" ? "Blocked" : "Always allow";
    const x = document.createElement("button");
    x.type = "button";
    x.className = "fx-x";
    x.setAttribute("aria-label", `Remove exception for ${s.name}`);
    x.textContent = "✕";
    x.addEventListener("click", async () => {
      try {
        await setFriendSenderRule(frameId, s.user_id, "ask");
        renderFriendRules();
        toast(`${s.name.split(" ")[0]} now follows the frame setting`);
      } catch (err) {
        toast(err.message);
      }
    });
    row.append(av, nm, pill, x);
    list.appendChild(row);
  }

  // Picker: everyone without a relevant exception, filtered by search.
  const picker = $("#friendRulePicker");
  if (!picker || picker.classList.contains("hidden")) return;
  $$("#friendRulePicker .seg-btn").forEach((b) => {
    const on = b.dataset.rule === friendRules.pickRule;
    b.classList.toggle("active", on);
    b.setAttribute("aria-checked", on ? "true" : "false");
    b.classList.toggle("hidden", b.dataset.rule === "auto" && mode === "auto");
  });
  const q = ($("#friendRuleSearch").value || "").trim().toLowerCase();
  const candidates = friendRules.senders.filter((s) => !relevantException(s));
  $("#friendRuleSearch").classList.toggle("hidden", candidates.length < 6);
  const results = $("#friendRuleResults");
  results.textContent = "";
  const shown = candidates.filter((s) => !q || s.name.toLowerCase().includes(q));
  for (const s of shown) {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "fx-option";
    b.setAttribute("role", "option");
    const av = makeAvatarEl(s.name, "", s.avatar_url);
    av.classList.add("fx-avatar");
    const nm = document.createElement("span");
    nm.className = "fx-name";
    nm.textContent = s.name;
    const act = document.createElement("span");
    act.className = "fx-option-act";
    act.textContent = friendRules.pickRule === "block" ? "Block" : "Allow";
    b.append(av, nm, act);
    b.addEventListener("click", async () => {
      const rule = friendRules.pickRule;
      try {
        await setFriendSenderRule(frameId, s.user_id, rule);
        setFriendRulePicker(false);
        renderFriendRules();
        const first = s.name.split(" ")[0];
        toast(rule === "block" ? `${first} can't send photos to this frame` : `${first}'s photos will show without asking`);
      } catch (err) {
        toast(err.message);
      }
    });
    results.appendChild(b);
  }
  if (!shown.length) {
    const p = document.createElement("p");
    p.className = "fx-empty";
    p.textContent = candidates.length ? `No friend named "${$("#friendRuleSearch").value.trim()}".` : "Every friend already has an exception.";
    results.appendChild(p);
  }
}

async function loadFriendSendersUi(frameId) {
  friendRules.frameId = frameId;
  friendRules.senders = [];
  friendRules.pickRule = "auto";
  setFriendRulePicker(false);
  syncFriendSendersVisibility();
  try {
    const senders = (await api(`/api/frames/${frameId}/friend-senders`)).senders || [];
    if (state.activeFrameId !== frameId) return;
    friendRules.senders = senders;
  } catch {
    return;
  }
  syncFriendSendersVisibility();
}

function bindFriendRuleControls() {
  $("#friendRuleAddBtn")?.addEventListener("click", () => setFriendRulePicker(true));
  $("#friendRuleCancelBtn")?.addEventListener("click", () => setFriendRulePicker(false));
  $("#friendRuleSearch")?.addEventListener("input", renderFriendRules);
  $$("#friendRulePicker .seg-btn").forEach((b) =>
    b.addEventListener("click", () => {
      friendRules.pickRule = b.dataset.rule;
      renderFriendRules();
    }),
  );
}

async function loadFrameMembersUi(frameId) {
  const box = $("#frameMembersBox");
  const list = $("#frameMembersList");
  const addWrap = $("#memberAddWrap");
  if (!box || !list) return;
  list.textContent = "";
  shareState.peers = [];
  setSharePicker(false);
  const lbl = sensName();
  try {
    const data = await api(`/api/frames/${frameId}/members`);
    const members = data.members || [];
    const peers = data.eligible_peers || [];
    const ownerCount = members.filter((m) => m.role === "owner").length;

    if (!members.length) {
      const p = document.createElement("p");
      p.className = "field-hint";
      p.style.margin = "4px 0";
      p.textContent = "Only you can view photos on this frame.";
      list.appendChild(p);
    } else {
      for (const m of members) {
        const row = document.createElement("div");
        row.className = "frame-member-row";

        const info = document.createElement("div");
        info.className = "frame-member-info";
        const nm = document.createElement("div");
        nm.className = "frame-member-name";
        nm.textContent = m.name || m.email;
        const em = document.createElement("div");
        em.className = "frame-member-email";
        em.textContent = m.email;
        info.append(nm, em);

        const right = document.createElement("div");
        right.className = "frame-member-right";
        const pill = document.createElement("span");
        pill.className = "member-role-pill";
        pill.textContent = m.role === "viewer" ? "Can view" : m.role === "editor" ? "Editor" : "Owner";
        right.appendChild(pill);

        if (data.can_manage && m.role !== "owner") {
          const sensLbl = document.createElement("label");
          sensLbl.className = "member-sens-toggle";
          sensLbl.title = `Allow ${m.name || m.email} to view ${lbl} photos on this frame`;
          const cb = document.createElement("input");
          cb.type = "checkbox";
          cb.checked = Boolean(m.can_view_sensitive);
          cb.addEventListener("change", async () => {
            try {
              await api(`/api/frames/${frameId}/members/${m.user_id}`, {
                method: "PATCH",
                headers: { "Content-Type": "application/json" },
                body: JSON.stringify({ can_view_sensitive: cb.checked }),
              });
              toast(
                cb.checked
                  ? `${m.name || m.email} can now view ${lbl} photos on this frame`
                  : `${m.name || m.email} can no longer see ${lbl} photos`
              );
            } catch (err) {
              cb.checked = !cb.checked;
              toast(err.message);
            }
          });
          const sp = document.createElement("span");
          sp.textContent = `See ${lbl}`;
          sensLbl.append(cb, sp);
          right.appendChild(sensLbl);
        }

        const canRemove = data.can_manage && !(m.role === "owner" && ownerCount <= 1);
        if (canRemove) {
          const rm = document.createElement("button");
          rm.type = "button";
          rm.className = "link-btn danger-link";
          rm.textContent = "Remove";
          rm.addEventListener("click", async () => {
            try {
              await api(`/api/frames/${frameId}/members/${m.user_id}`, { method: "DELETE" });
              toast(`Removed ${m.name || m.email}`);
              await loadFrameMembersUi(frameId);
            } catch (err) {
              toast(err.message);
            }
          });
          right.appendChild(rm);
        }

        row.append(info, right);
        list.appendChild(row);
      }
    }

    if (addWrap) {
      if (!peers.length) {
        addWrap.classList.add("hidden");
      } else {
        addWrap.classList.remove("hidden");
        shareState.peers = [...peers].sort((a, b) => (a.name || a.email).localeCompare(b.name || b.email));
      }
    }
  } catch (_) {}
}

// Battery slider: minutes between "anything new?" check-ins on battery, left to right
// (Longest battery -> Most responsive). Must match CHECKIN_STEPS on the server.
const POWER_STEPS = [0, 360, 180, 60, 15];

function fmtEvery(mins) {
  if (mins < 60) return `${mins} minutes`;
  const h = mins / 60;
  return h === 1 ? "hour" : `${h} hours`;
}

// One plain sentence for the slider's position, given the photo-change interval.
function updatePowerSays() {
  const out = $("#powerSays");
  if (!out) return;
  const mins = POWER_STEPS[parseInt($("#setPower").value, 10)] ?? 0;
  const hours = parseInt($("#setRefreshHours").value, 10) || 24;
  const change = hours === 168 ? "once a week" : `every ${hours} hours`;
  // Every photo change redraws the screen, so the shortest interval gets a battery note.
  const often = hours <= 3 ? " Changing the photo this often uses more battery." : "";
  if (mins === 0) {
    out.textContent = `Only when the photo changes (${change}). A “show next” or a new note waits until then, or until someone presses the button.${often}`;
  } else if (mins >= hours * 60) {
    out.textContent = `Every ${fmtEvery(mins)}, but the photo already changes ${change}, so this works the same as the left end.${often}`;
  } else {
    const cost = mins <= 15 ? " Uses the most battery." : often || (mins <= 60 ? " Uses a little more battery." : "");
    out.textContent = `Every ${fmtEvery(mins)}. A “show next” or a new note shows up within ${mins === 60 ? "an hour" : fmtEvery(mins)}.${cost}`;
  }
}

async function openSettingsDrawer() {
  const f = activeFrame();
  if (!f) return;
  const isOwner = isOwnerActiveFrame();
  $$("#settingsDrawer .owner-only").forEach((el) => el.classList.toggle("hidden", !isOwner));

  $("#setFrameName").value = f.name;
  $("#setFrameSubtitle").value = f.subtitle || "";
  if ($("#setDisplayProfile")) {
    $("#setDisplayProfile").value = f.display_profile || "spectra6_73";
  }
  if ($("#setBoardId")) {
    $("#setBoardId").value = f.board_id || "waveshare-photopainter-73";
  }
  $("#setOrientation").value = f.orientation || "landscape";
  $("#setRefreshHours").value = String(f.refresh_hours || 24);
  $("#setPower").value = String(Math.max(0, POWER_STEPS.indexOf(f.checkin_minutes || 0)));
  updatePowerSays();
  $("#setShuffle").checked = Boolean(f.shuffle);
  if ($("#setGuestMode")) $("#setGuestMode").checked = Boolean(f.guest_mode);
  $("#setAllowFriendNotes").checked = f.allow_friend_notes !== false;
  if ($("#setFriendPhotoMode")) $("#setFriendPhotoMode").value = f.friend_photo_mode || "approve";
  if ($("#setIsNsfw")) $("#setIsNsfw").checked = Boolean(f.is_nsfw);
  $("#setAllowOpenWifi").checked = Boolean(f.allow_open_wifi);
  $("#setFirmwareChannel").value = f.firmware_channel || "stable";
  const installed = f.firmware_version ? `v${f.firmware_version}` : "Unknown";
  const latest = f.latest_firmware_version ? `v${f.latest_firmware_version}` : "";
  $("#setFirmwareStatus").value = latest ? `${installed} (latest ${latest})` : installed;
  $("#pairManifestUrl").value = `${window.location.origin}/api/device/${f.slug}/manifest`;
  $("#pairToken").value = f.token || "";

  const list = $("#wifiNetworksList");
  list.innerHTML = "";
  renderOnFrameWifi(f, null);
  try {
    const wifiData = await api(`/api/frames/${f.id}/wifi`);
    $("#setAllowOpenWifi").checked = Boolean(wifiData.allow_open_wifi);
    const serverNets = wifiData.networks || [];
    const onFrameSsids = Array.isArray(wifiData.on_frame?.ssids) ? wifiData.on_frame.ssids : [];
    renderOnFrameWifi(f, wifiData.on_frame, serverNets);
    if (serverNets.length) {
      serverNets.forEach((n) => list.appendChild(createWifiRow(n, onFrameSsids)));
    } else {
      // Nothing managed here yet: start from what's already on the frame so saving
      // keeps those networks (blank password = the frame keeps its saved one).
      onFrameSsids.forEach((ssid) => list.appendChild(createWifiRow({ ssid }, onFrameSsids)));
    }
  } catch (err) {
    toast(err.message);
  }
  if (!list.children.length) {
    list.appendChild(createWifiRow());
  }
  renumberWifiRows();
  state.wifiFormSnapshot = wifiFormSignature();
  if (isOwner) {
    loadFrameMembersUi(f.id);
    loadFriendSendersUi(f.id);
  }
  $("#settingsDrawer").classList.remove("hidden");
}

function closeModal(id) {
  if (id === "tourModal" && !$("#tourModal").classList.contains("hidden")) {
    endTour({ completed: false });
    return;
  }
  $(`#${id}`).classList.add("hidden");
  if (id === "adminModal") {
    stopMetricsAutoRefresh();
    stopAdminLive();
    document.body.classList.remove("admin-open");
    if (new URLSearchParams(window.location.search).has("admin")) window.history.replaceState({}, "", "/");
  }
}

function closeMobileSidebar() {
  $("#sidebar").classList.remove("open");
  $("#sidebarBackdrop").classList.remove("open");
}

// ---------- Board Notes & Threaded Comments ----------

async function refreshActiveNotesBadge(frameId) {
  const badge = $("#notesCountBadge");
  if (!badge || !frameId) return;
  try {
    const res = await api(`/api/frames/${frameId}/notes`);
    const count = (res.notes || []).length;
    badge.textContent = String(count);
    badge.classList.toggle("hidden", count === 0);
  } catch (_) {
    badge.classList.add("hidden");
  }
}

// Opens notes on a friend's frame from a notification link.
async function openFriendNotes(frameId) {
  const find = () => (state.friendsData?.accepted || []).flatMap((p) => p.frames || []).find((f) => f.id === frameId);
  if (!find()) {
    try {
      state.friendsData = await api("/api/friends");
    } catch (_) {}
  }
  const f = find();
  if (f) await openNotesDrawer(f.id, f.name);
  else toast("That frame's notes aren't available anymore");
}

// "your frame", "Alex's frame", or "this frame" when it's shared or we don't know whose it is.
function whoseFrame(frameId) {
  const mine = state.frames.find((f) => f.id === frameId);
  if (mine) return mine.user_role === "owner" || mine.user_role === "editor" ? "your frame" : "this frame";
  const owners = (state.friendsData?.accepted || []).filter((p) => (p.frames || []).some((f) => f.id === frameId));
  const first = owners.length === 1 ? (owners[0].name || "").trim().split(" ")[0] : "";
  return first ? `${first}'s frame` : "this frame";
}

async function openNotesDrawer(frameId = null, frameName = null) {
  const f = frameId ? { id: frameId, name: frameName || "Friend's Frame" } : activeFrame();
  if (!f) return;
  state.notesTargetFrameId = f.id;
  state.notesTargetFrameName = f.name;
  $("#notesDrawerTitle").textContent = `Board Notes · ${f.name}`;
  $("#notesDrawerSub").textContent = `Leave a note on ${whoseFrame(f.id)}, or reply to one below.`;
  $("#notesDrawer").classList.remove("hidden");
  await refreshNotesDrawer();
}

async function refreshNotesDrawer() {
  if (!state.notesTargetFrameId) return;
  try {
    const res = await api(`/api/frames/${state.notesTargetFrameId}/notes`);
    state.notes = res.notes || [];
    renderNotesList();
    clearNoteNotifications(state.notes);
    if (state.notesTargetFrameId === state.activeFrameId) {
      const badge = $("#notesCountBadge");
      badge.textContent = String(state.notes.length);
      badge.classList.toggle("hidden", state.notes.length === 0);
    }
  } catch (err) {
    toast(err.message);
  }
}

// "Dec 22, 4:47 PM", with the year once it isn't this year.
function fmtNoteTime(iso) {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  const opts = { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" };
  if (d.getFullYear() !== new Date().getFullYear()) opts.year = "numeric";
  return d.toLocaleString(undefined, opts);
}

function renderNotesList() {
  const wrap = $("#notesList");
  wrap.innerHTML = "";
  if (!state.notes.length) {
    wrap.innerHTML = `<p class="field-hint">No notes yet. Post a message above to display it on the e-ink frame!</p>`;
    return;
  }
  const myId = state.user?.id || "local-admin";
  for (const note of state.notes) {
    const card = document.createElement("article");
    card.className = "note-card";
    const dt = fmtNoteTime(note.created_at);
    const canDel = isAdminUser() || note.author_user_id === myId || (state.notesTargetFrameId === state.activeFrameId && canEditActiveFrame());
    card.innerHTML = `
      <div class="note-card-head">
        <div>
          <span class="note-author"></span>
          <span class="note-time"> · ${dt}</span>
        </div>
        <div style="display:flex;align-items:center;gap:6px;">
          ${note.show_on_screen ? `<span class="note-onscreen-pill">Shown on e-ink</span>` : ""}
          ${canDel ? `<button type="button" class="link-btn danger-link note-del-btn">Remove</button>` : ""}
        </div>
      </div>
      <p class="note-body"></p>
      <div class="note-comments">
        <div class="comments-thread"></div>
        <form class="comment-form">
          <input type="text" maxlength="280" required placeholder="Add a comment..." />
          <button class="btn-secondary btn-sm" type="submit">Reply</button>
        </form>
      </div>
    `;
    card.querySelector(".note-author").textContent = note.author_name;
    card.querySelector(".note-body").textContent = note.body;

    const delBtn = card.querySelector(".note-del-btn");
    if (delBtn) {
      delBtn.addEventListener("click", async () => {
        try {
          await api(`/api/frames/${state.notesTargetFrameId}/notes/${note.id}`, { method: "DELETE" });
          toast("Note removed");
          await refreshNotesDrawer();
          if (state.activeView === "home") {
            await loadFrames(true);
            if (isSocialEnabled()) { await refreshFriendsBadge(); renderHomeView(); }
          } else if (state.notesTargetFrameId === state.activeFrameId) {
            await loadPhotos(state.activeFrameId);
          }
        } catch (err) {
          toast(err.message);
        }
      });
    }

    const thread = card.querySelector(".comments-thread");
    for (const c of note.comments || []) {
      const item = document.createElement("div");
      item.className = "comment-item";
      const strong = document.createElement("strong");
      strong.textContent = c.author_name;
      const span = document.createElement("span");
      span.textContent = c.body;
      const text = document.createElement("div");
      text.className = "comment-text";
      text.append(strong, span);
      const time = document.createElement("time");
      time.className = "comment-time";
      time.dateTime = c.created_at;
      time.textContent = fmtNoteTime(c.created_at);
      item.append(text, time);
      thread.appendChild(item);
    }

    card.querySelector(".comment-form").addEventListener("submit", async (e) => {
      e.preventDefault();
      const inp = e.target.querySelector("input");
      const text = inp.value.trim();
      if (!text) return;
      try {
        await api(`/api/notes/${note.id}/comments`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ body: text }),
        });
        inp.value = "";
        await refreshNotesDrawer();
      } catch (err) {
        toast(err.message);
      }
    });

    wrap.appendChild(card);
  }
}

// ---------- Segregated Friends Modal ----------

async function loadSocialData() {
  const [friends, circle] = await Promise.all([
    api("/api/friends"),
    api("/api/circle").catch(() => ({ members: [], circles: [], hidden: false })),
  ]);
  state.friendsData = friends;
  state.circleData = circle;
  const incomingCount = (friends.incoming || []).length;
  const badge = $("#friendsBadge");
  if (badge) {
    badge.textContent = String(incomingCount);
    badge.classList.toggle("hidden", incomingCount === 0);
  }
  return { friends, circle };
}

async function refreshFriendsBadge() {
  if (!isSocialEnabled()) return;
  try {
    await loadSocialData();
  } catch (_) {}
}

async function openFriendsModal() {
  if (!isSocialEnabled()) return;
  closeMobileSidebar();
  if ($("#circleSearch")) $("#circleSearch").value = "";
  $("#friendsModal").classList.remove("hidden");
  await refreshFriendsModal();
}

async function refreshFriendsModal() {
  try {
    const { friends, circle } = await loadSocialData();
    renderFriendsModal(friends, circle);
  } catch (err) {
    toast(err.message);
  }
}

// Re-render whatever is showing after a friendship change.
async function afterSocialChange() {
  if (!$("#friendsModal").classList.contains("hidden")) await refreshFriendsModal();
  else await refreshFriendsBadge();
  if (!$("#homeView")?.classList.contains("hidden")) renderHomeView();
}

// One person row: avatar, name, small meta line, actions on the right.
function personRow({ name, avatarUrl, meta = [], actions = [] }) {
  const row = document.createElement("div");
  row.className = "person-row";
  const av = makeAvatarEl(name, "", avatarUrl);
  av.classList.add("person-avatar");
  const main = document.createElement("div");
  main.className = "person-main";
  const nm = document.createElement("div");
  nm.className = "person-name";
  nm.textContent = name || "Someone";
  main.appendChild(nm);
  if (meta.length) {
    const m = document.createElement("div");
    m.className = "person-meta";
    for (const bit of meta) {
      const span = document.createElement("span");
      span.className = bit.cls || "";
      span.textContent = bit.t;
      m.appendChild(span);
    }
    main.appendChild(m);
  }
  const acts = document.createElement("div");
  acts.className = "person-actions";
  actions.forEach((a) => acts.appendChild(a));
  row.append(av, main, acts);
  return row;
}

function makeBtn(label, cls, onClick) {
  const b = document.createElement("button");
  b.type = "button";
  b.className = cls;
  b.textContent = label;
  if (onClick) {
    b.addEventListener("click", async () => {
      b.disabled = true;
      try {
        await onClick(b);
      } catch (err) {
        toast(err.message);
      } finally {
        b.disabled = false;
      }
    });
  }
  return b;
}

function relationPill(text, cls = "") {
  const span = document.createElement("span");
  span.className = `relation-pill ${cls}`.trim();
  span.textContent = text;
  return span;
}

// Add / Accept from the circle list or home. The server accepts if they already asked.
async function addCircleFriend(member) {
  const res = await api("/api/friends/request", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ user_id: member.user_id }),
  });
  const first = (member.name || "them").split(" ")[0];
  toast(res.relation === "friends" ? `You and ${first} are now friends` : `Request sent to ${first}`);
  await afterSocialChange();
}

async function respondFriend(friendshipId, action, name) {
  await api(`/api/friends/${friendshipId}/respond`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ action }),
  });
  if (action === "accept") toast(`You and ${(name || "your friend").split(" ")[0]} are now friends`);
  await afterSocialChange();
}

// Small "⋯" menu for the rare, destructive actions (end a friendship, cancel a request).
function rowMenu(items, label) {
  const wrap = document.createElement("div");
  wrap.className = "row-menu";
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "row-menu-btn";
  btn.setAttribute("aria-label", label);
  btn.setAttribute("aria-haspopup", "menu");
  btn.setAttribute("aria-expanded", "false");
  btn.textContent = "⋯";
  const menu = document.createElement("div");
  menu.className = "row-menu-list hidden";
  menu.setAttribute("role", "menu");
  for (const it of items) {
    const b = document.createElement("button");
    b.type = "button";
    b.setAttribute("role", "menuitem");
    b.className = it.danger ? "danger" : "";
    b.textContent = it.label;
    b.addEventListener("click", async (e) => {
      e.stopPropagation();
      closeRowMenus();
      try {
        await it.run();
      } catch (err) {
        toast(err.message);
      }
    });
    menu.appendChild(b);
  }
  btn.addEventListener("click", (e) => {
    e.stopPropagation();
    const willOpen = menu.classList.contains("hidden");
    closeRowMenus();
    menu.classList.toggle("hidden", !willOpen);
    btn.setAttribute("aria-expanded", willOpen ? "true" : "false");
  });
  wrap.append(btn, menu);
  return wrap;
}

function closeRowMenus() {
  $$(".row-menu-list").forEach((m) => m.classList.add("hidden"));
  $$(".row-menu-btn").forEach((b) => b.setAttribute("aria-expanded", "false"));
}

async function endFriendship(friendshipId, doneMsg) {
  await api(`/api/friends/${friendshipId}`, { method: "DELETE" });
  if (doneMsg) toast(doneMsg);
  await afterSocialChange();
}

// One state per person, right-aligned. Rare actions live in the ⋯ menu.
function personActions(p) {
  const first = (p.name || "them").split(" ")[0];
  if (p.relation === "friends") {
    return [
      relationPill("Friends", "ok"),
      rowMenu([{
        label: `Unfriend ${first}`,
        danger: true,
        run: async () => {
          if (!confirm(`Unfriend ${p.name || "this person"}? You can add each other again later.`)) return;
          await endFriendship(p.friendship_id, `You and ${first} are no longer friends`);
        },
      }], `More options for ${p.name}`),
    ];
  }
  if (p.relation === "requested") {
    return [
      relationPill("Requested"),
      rowMenu([{ label: "Cancel request", run: () => endFriendship(p.friendship_id, "Request cancelled") }], `More options for ${p.name}`),
    ];
  }
  if (p.relation === "incoming") {
    return [
      makeBtn("Accept", "btn-primary-pill btn-sm", () => respondFriend(p.friendship_id, "accept", p.name)),
      rowMenu([{ label: "Decline", run: () => respondFriend(p.friendship_id, "decline", p.name) }], `More options for ${p.name}`),
    ];
  }
  return [makeBtn("Add friend", "btn-secondary btn-sm", () => addCircleFriend(p))];
}

function emptyNote(text) {
  const p = document.createElement("p");
  p.className = "people-empty";
  p.textContent = text;
  return p;
}

// Everyone you can connect with, each listed exactly once, grouped by circle.
// Incoming requests are shown above in "Waiting for you", so they're skipped here.
function buildPeopleGroups(friends, circle) {
  const circles = circle?.circles || [];
  const members = (circle?.members || []).filter((m) => m.relation !== "incoming");
  const groups = circles.map((name) => ({ title: `${name} circle`, people: [] }));
  for (const m of members) {
    const idx = Math.max(0, circles.indexOf((m.circles || [])[0]));
    if (groups[idx]) groups[idx].people.push(m);
  }
  // Friends or sent requests outside your circles (e.g. made before circles existed).
  const listed = new Set((circle?.members || []).map((m) => m.user_id));
  const others = [];
  for (const f of friends.accepted || []) {
    if (!listed.has(f.user_id)) others.push({ ...f, relation: "friends", has_frame: (f.frames || []).length > 0 });
  }
  for (const f of friends.outgoing || []) {
    if (!listed.has(f.user_id)) others.push({ ...f, relation: "requested" });
  }
  if (others.length) groups.push({ title: "Other friends", people: others });
  return groups.filter((g) => g.people.length);
}

function renderCircleDirectory(circle) {
  const list = $("#circleDirList");
  const search = $("#circleSearch");
  if (!list) return;
  list.textContent = "";
  const friends = state.friendsData || {};
  const groups = buildPeopleGroups(friends, circle);
  const total = groups.reduce((n, g) => n + g.people.length, 0);
  search.classList.toggle("hidden", total < 8);
  if (!(circle?.circles || []).length && !total) {
    list.appendChild(emptyNote("You're not in a circle yet. Whoever invited you to FrameHub can add you to one."));
    return;
  }
  if (!total) {
    if (!(friends.incoming || []).length) list.appendChild(emptyNote("No one else is in your circle yet."));
    return;
  }
  const q = (search.value || "").trim().toLowerCase();
  let shown = 0;
  for (const g of groups) {
    const people = q ? g.people.filter((p) => (p.name || "").toLowerCase().includes(q)) : g.people;
    if (!people.length) continue;
    const sec = document.createElement("div");
    sec.className = "people-group";
    const h = document.createElement("div");
    h.className = "section-mini-title";
    h.textContent = g.title;
    const ul = document.createElement("div");
    ul.className = "people-list";
    for (const p of people) {
      const meta = [];
      if (p.has_frame) meta.push({ t: "Has a frame", cls: "tag-frame" });
      ul.appendChild(personRow({ name: p.name || p.email, avatarUrl: p.avatar_url, meta, actions: personActions(p) }));
      shown++;
    }
    sec.append(h, ul);
    list.appendChild(sec);
  }
  if (!shown) list.appendChild(emptyNote(`No one named "${search.value.trim()}".`));
}

function renderFriendsModal(data, circle) {
  const incList = $("#friendsIncomingList");
  incList.textContent = "";
  const incoming = data.incoming || [];
  $("#friendsIncomingWrap").classList.toggle("hidden", !incoming.length);
  for (const req of incoming) {
    incList.appendChild(personRow({
      name: req.name || req.email,
      avatarUrl: req.avatar_url,
      meta: [{ t: "Wants to be friends", cls: "tag-incoming" }],
      actions: [
        makeBtn("Accept", "btn-primary-pill btn-sm", () => respondFriend(req.friendship_id, "accept", req.name)),
        makeBtn("Decline", "btn-ghost btn-sm", () => respondFriend(req.friendship_id, "decline", req.name)),
      ],
    }));
  }
  renderCircleDirectory(circle);
  if ($("#circleHiddenToggle")) $("#circleHiddenToggle").checked = Boolean(circle?.hidden);
}

// Home: a few people from your circle you aren't connected with yet.
function renderHomeCircleSuggestions() {
  const sec = $("#homeCircleSection");
  const row = $("#homeCircleRow");
  if (!sec || !row) return;
  row.textContent = "";
  const members = isSocialEnabled() ? (state.circleData?.members || []) : [];
  // Incoming requests already have their own banner above; suggest new people only.
  const open = members.filter((m) => m.relation === "none");
  // Frame owners first: they're the people you can send photos to.
  open.sort((a, b) => b.has_frame - a.has_frame);
  sec.classList.toggle("hidden", !open.length);
  for (const m of open.slice(0, 6)) {
    const card = document.createElement("article");
    card.className = "circle-card";
    const av = makeAvatarEl(m.name, "", m.avatar_url);
    av.classList.add("circle-card-avatar");
    const nm = document.createElement("div");
    nm.className = "circle-card-name";
    nm.textContent = m.name || "Someone";
    const sub = document.createElement("div");
    sub.className = "circle-card-sub";
    sub.textContent = m.has_frame ? "Has a frame" : "In your circle";
    const btn = makeBtn("Add friend", "btn-secondary btn-sm", () => addCircleFriend(m));
    card.append(av, nm, sub, btn);
    row.appendChild(card);
  }
}

// ---------- Admin Console (Fleet Overview, Observability, Users & RBAC, Circles, Wi-Fi Presets) ----------

let metricsPollTimer = null;
let latestMetricsData = null;

function stopMetricsAutoRefresh() {
  if (metricsPollTimer) {
    clearInterval(metricsPollTimer);
    metricsPollTimer = null;
  }
}

function syncMetricsAutoRefresh() {
  stopMetricsAutoRefresh();
  const modalOpen = !$("#adminModal").classList.contains("hidden");
  const tabActive = !$("#adminTabMetrics").classList.contains("hidden");
  const enabled = Boolean($("#obsAutoRefresh")?.checked);
  if (modalOpen && tabActive && enabled) {
    metricsPollTimer = setInterval(() => {
      // Don't poll from a tab nobody is looking at.
      if (document.hidden) return;
      refreshObservabilityMetrics(true);
    }, 10000);
  }
}

const ADMIN_GROUPS = { frames: ["fleet", "wifi"], people: ["users", "invites", "circles"], health: ["metrics", "diary"] };
const adminLastTab = { frames: "fleet", people: "users", health: "metrics" };

function adminGroupOf(tab) {
  return Object.keys(ADMIN_GROUPS).find((g) => ADMIN_GROUPS[g].includes(tab)) || "frames";
}

function setAdminTab(tab) {
  const group = adminGroupOf(tab);
  adminLastTab[group] = tab;
  $$("[data-admin-group]").forEach((b) => {
    const on = b.dataset.adminGroup === group;
    b.classList.toggle("active", on);
    b.setAttribute("aria-selected", on ? "true" : "false");
  });
  $$("[data-admin-subnav]").forEach((n) => n.classList.toggle("hidden", n.dataset.adminSubnav !== group));
  if (group !== "people") closeInvitePanel();
  $$("[data-admin-tab]").forEach((b) => b.classList.toggle("active", b.dataset.adminTab === tab));
  $("#adminModal").scrollTop = 0;
  closeFramePage();
  $("#adminTabFleet").classList.toggle("hidden", tab !== "fleet");
  $("#adminTabMetrics").classList.toggle("hidden", tab !== "metrics");
  $("#adminTabDiary").classList.toggle("hidden", tab !== "diary");
  $("#adminTabUsers").classList.toggle("hidden", tab !== "users");
  $("#adminTabInvites").classList.toggle("hidden", tab !== "invites");
  $("#adminTabCircles").classList.toggle("hidden", tab !== "circles");
  $("#adminTabWifi").classList.toggle("hidden", tab !== "wifi");
  if (tab === "metrics") {
    refreshObservabilityMetrics(false);
  } else if (tab === "diary") {
    refreshUsageDiary();
  }
  diaryTrackScreenChange();
  syncMetricsAutoRefresh();
  if (!$("#adminModal").classList.contains("hidden")) window.history.replaceState({}, "", `/?admin=${tab}`);
}

const ADMIN_TABS = ["fleet", "wifi", "users", "invites", "circles", "metrics", "diary"];

// While Admin is open and on screen: refresh every 30s and on returning to the app, so
// accepted invites, new people and frame check-ins show up without reloading.
let adminLiveTimer = null;
let adminLiveBusy = false;
function adminEditing() {
  const a = document.activeElement;
  const typing = a && $("#adminModal").contains(a) && /^(INPUT|TEXTAREA|SELECT)$/.test(a.tagName) && a.type !== "checkbox";
  const menuOpen = Boolean($("#adminModal .row-menu-list:not(.hidden)"));
  const inviting = !$("#invitePanel")?.classList.contains("hidden");
  return typing || menuOpen || inviting;
}

async function refreshAdminQuietly() {
  if (adminLiveBusy || document.hidden || $("#adminModal").classList.contains("hidden") || adminEditing()) return;
  adminLiveBusy = true;
  try {
    const before = new Set((state.adminData?.users || []).map((u) => u.id));
    const data = await api("/api/admin/overview");
    if ($("#adminModal").classList.contains("hidden") || adminEditing()) return;
    state.adminData = data;
    renderAdminKpis(data.stats);
    renderAdminFleet(data.frames);
    loadFleetHealth();
    loadFramePage();
    renderAdminUsers(data.users, data.frames, data.circles || []);
    renderAdminInvites(data.invites || []);
    renderAdminCircles(data.circles || []);
    renderAdminPresets(data.wifi_presets);
    if (before.size) {
      for (const u of data.users || []) {
        if (!before.has(u.id)) toast(`${u.name || u.email} just joined FrameHub`);
      }
    }
  } catch (err) {
    // Signed out or no longer an admin: stop checking.
    if (/sign in|admin privileges|401|403/i.test(err.message || "")) stopAdminLive();
  } finally {
    adminLiveBusy = false;
  }
}

function startAdminLive() {
  stopAdminLive();
  adminLiveTimer = setInterval(refreshAdminQuietly, 30000);
}

function stopAdminLive() {
  if (adminLiveTimer) clearInterval(adminLiveTimer);
  adminLiveTimer = null;
}

document.addEventListener("visibilitychange", () => {
  if (!document.hidden && adminLiveTimer) refreshAdminQuietly();
});

async function openAdminConsole(initialTab = "fleet") {
  if (!isAdminUser()) return;
  closeMobileSidebar();
  $("#adminModal").classList.remove("hidden");
  startAdminLive();
  document.body.classList.add("admin-open");
  setAdminTab(initialTab);
  await refreshAdminConsole();
}

function fmtUptime(secs) {
  const s = Math.max(0, Math.floor(secs || 0));
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  if (d > 0) return `${d}d ${h}h ${m}m`;
  if (h > 0) return `${h}h ${m}m`;
  if (m > 0) return `${m}m ${s % 60}s`;
  return `${s}s`;
}

async function refreshObservabilityMetrics(silent = false) {
  try {
    const data = await api("/api/admin/metrics");
    latestMetricsData = data;
    renderObservabilityDashboard(data);
  } catch (err) {
    // Signed out or no longer an admin: stop asking every 10 seconds.
    if (/sign in|admin privileges|401|403/i.test(err.message || "")) stopMetricsAutoRefresh();
    if (!silent) toast(err.message);
  }
}

// Chart colors come from the stylesheet, so they follow light / dark mode.
function themeColor(name, fallback) {
  const v = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
  return v || fallback;
}

function createSvgEl(tag, attrs = {}) {
  const el = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [k, v] of Object.entries(attrs)) {
    el.setAttribute(k, String(v));
  }
  return el;
}

function renderTrafficChart(buckets) {
  const box = $("#obsTrafficChart");
  box.textContent = "";
  const W = 460;
  const H = 152;
  const padL = 30;
  const padR = 8;
  const padT = 12;
  const padB = 24;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;
  const list = buckets && buckets.length ? buckets : [];
  const maxVal = Math.max(4, ...list.map((b) => b.requests || 0));

  const svg = createSvgEl("svg", { viewBox: `0 0 ${W} ${H}`, role: "img", "aria-label": "Request traffic chart" });

  // Horizontal grid lines + y labels
  for (let i = 0; i <= 2; i++) {
    const val = Math.round((maxVal * (2 - i)) / 2);
    const y = padT + (plotH * i) / 2;
    svg.appendChild(createSvgEl("line", { x1: padL, y1: y, x2: W - padR, y2: y, stroke: themeColor("--border", "#e6e8ec"), "stroke-dasharray": i === 2 ? "" : "3,3" }));
    const lbl = createSvgEl("text", { x: padL - 6, y: y + 3.5, "text-anchor": "end", fill: themeColor("--ink-muted", "#6b7280"), "font-size": "9.5" });
    lbl.textContent = String(val);
    svg.appendChild(lbl);
  }

  const n = Math.max(1, list.length);
  const slotW = plotW / n;
  const barW = Math.max(3, Math.min(11, slotW - 3));

  list.forEach((b, i) => {
    const reqs = b.requests || 0;
    const errs = b.errors || 0;
    const x = padL + i * slotW + (slotW - barW) / 2;
    const reqH = (reqs / maxVal) * plotH;
    const errH = (errs / maxVal) * plotH;

    if (reqs > 0) {
      const rect = createSvgEl("rect", {
        x: x.toFixed(1),
        y: (padT + plotH - reqH).toFixed(1),
        width: barW.toFixed(1),
        height: Math.max(1.5, reqH).toFixed(1),
        rx: 2,
        fill: themeColor("--ink", "#111827"),
        opacity: "0.86",
      });
      const t = createSvgEl("title");
      t.textContent = `${b.label} UTC · ${reqs} req (${errs} err)`;
      rect.appendChild(t);
      svg.appendChild(rect);
    }
    if (errs > 0) {
      const erect = createSvgEl("rect", {
        x: x.toFixed(1),
        y: (padT + plotH - errH).toFixed(1),
        width: barW.toFixed(1),
        height: Math.max(2, errH).toFixed(1),
        rx: 2,
        fill: themeColor("--chart-red", "#dc2626"),
      });
      svg.appendChild(erect);
    }
    if (i === 0 || i === Math.floor(n / 2) || i === n - 1) {
      const xl = createSvgEl("text", {
        x: (x + barW / 2).toFixed(1),
        y: H - 6,
        "text-anchor": i === 0 ? "start" : i === n - 1 ? "end" : "middle",
        fill: themeColor("--ink-muted", "#6b7280"),
        "font-size": "9.5",
      });
      xl.textContent = b.label;
      svg.appendChild(xl);
    }
  });

  box.appendChild(svg);
}

function renderActivityChart(days) {
  const box = $("#obsActivityChart");
  box.textContent = "";
  const W = 460;
  const H = 152;
  const padL = 30;
  const padR = 8;
  const padT = 12;
  const padB = 24;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;
  const list = days && days.length ? days : [];
  const maxVal = Math.max(4, ...list.flatMap((d) => [d.photos_uploaded || 0, d.notes_posted || 0, d.device_pings || 0]));

  const svg = createSvgEl("svg", { viewBox: `0 0 ${W} ${H}`, role: "img", "aria-label": "7-day activity chart" });

  for (let i = 0; i <= 2; i++) {
    const val = Math.round((maxVal * (2 - i)) / 2);
    const y = padT + (plotH * i) / 2;
    svg.appendChild(createSvgEl("line", { x1: padL, y1: y, x2: W - padR, y2: y, stroke: themeColor("--border", "#e6e8ec"), "stroke-dasharray": i === 2 ? "" : "3,3" }));
    const lbl = createSvgEl("text", { x: padL - 6, y: y + 3.5, "text-anchor": "end", fill: themeColor("--ink-muted", "#6b7280"), "font-size": "9.5" });
    lbl.textContent = String(val);
    svg.appendChild(lbl);
  }

  const n = Math.max(1, list.length);
  const groupW = plotW / n;
  const barW = Math.min(12, Math.max(6, (groupW - 18) / 3));

  list.forEach((d, i) => {
    const gx = padL + i * groupW + (groupW - barW * 3 - 4) / 2;
    const series = [
      { v: d.photos_uploaded || 0, c: themeColor("--brass", "#a8762d"), name: "Photos" },
      { v: d.notes_posted || 0, c: themeColor("--chart-blue", "#2c58a6"), name: "Notes" },
      { v: d.device_pings || 0, c: themeColor("--ok", "#15803d"), name: "Device syncs" },
    ];
    series.forEach((s, si) => {
      const h = (s.v / maxVal) * plotH;
      const rect = createSvgEl("rect", {
        x: (gx + si * (barW + 2)).toFixed(1),
        y: (padT + plotH - h).toFixed(1),
        width: barW.toFixed(1),
        height: Math.max(s.v > 0 ? 2 : 0, h).toFixed(1),
        rx: 2,
        fill: s.c,
      });
      const t = createSvgEl("title");
      t.textContent = `${d.date} · ${s.name}: ${s.v}`;
      rect.appendChild(t);
      svg.appendChild(rect);
    });
    const xl = createSvgEl("text", {
      x: (padL + i * groupW + groupW / 2).toFixed(1),
      y: H - 6,
      "text-anchor": "middle",
      fill: themeColor("--ink-muted", "#6b7280"),
      "font-size": "9.5",
    });
    xl.textContent = d.date.slice(5);
    svg.appendChild(xl);
  });

  box.appendChild(svg);
}

function createBatterySparkline(samples) {
  const pts = (samples || []).map((s) => s.battery_pct).filter((v) => v != null);
  const svg = createSvgEl("svg", { viewBox: "0 0 72 22", class: "obs-spark" });
  if (pts.length < 2) {
    svg.appendChild(createSvgEl("line", { x1: 2, y1: 11, x2: 70, y2: 11, stroke: themeColor("--border-strong", "#d1d5db"), "stroke-dasharray": "2,2" }));
    return svg;
  }
  const coords = pts.map((val, i) => {
    const x = 2 + (i / (pts.length - 1)) * 68;
    const y = 20 - (Math.max(0, Math.min(100, val)) / 100) * 18;
    return `${x.toFixed(1)},${y.toFixed(1)}`;
  });
  const last = pts[pts.length - 1];
  const color = last <= 20 ? "#dc2626" : last <= 45 ? "#d97706" : "#15803d";
  svg.appendChild(createSvgEl("polyline", { points: coords.join(" "), fill: "none", stroke: color, "stroke-width": "1.8", "stroke-linecap": "round", "stroke-linejoin": "round" }));
  return svg;
}

function countryName(code) {
  try {
    return new Intl.DisplayNames([navigator.language || "en"], { type: "region" }).of(code) || code;
  } catch (_) {
    return code;
  }
}

function renderClientErrors(ce) {
  const box = $("#obsClientErrors");
  if (!box) return;
  box.textContent = "";
  const groups = ce?.groups || [];
  $("#obsClientErrSub").textContent = groups.length
    ? `${ce.total_7d} in the last 7 days`
    : "Last 7 days";
  if (!groups.length) {
    const p = document.createElement("p");
    p.className = "obs-errors-empty";
    p.textContent = "None. The app is running cleanly on everyone's devices.";
    box.appendChild(p);
    return;
  }
  for (const g of groups) {
    const row = document.createElement("div");
    row.className = "obs-error-row";
    const msg = document.createElement("div");
    msg.className = "obs-error-msg";
    msg.textContent = g.message;
    const meta = document.createElement("div");
    meta.className = "obs-error-meta";
    const where = g.source ? `${g.source}${g.line ? `:${g.line}` : ""}` : "";
    const who = g.people > 1 ? `${g.people} people` : g.someone || "1 person";
    meta.textContent = [`${g.count}×`, who, g.agent, where, g.page && `on ${g.page}`, `last ${fleetAgo(g.last_at)}`]
      .filter(Boolean)
      .join(" · ");
    row.append(msg, meta);
    box.appendChild(row);
  }
}

// How people use FrameHub: notifications on, in-app browsers, home-screen app.
// Helps decide whether nudges (like an "Open in Safari" tip) are worth adding.
function renderAdoptionKpis(e) {
  const wrap = $("#obsAdoptionKpis");
  if (!wrap) return;
  wrap.textContent = "";
  if (!e) return;
  const people = e.people || 0;
  const pct = (n) => (people ? `${Math.round((n / people) * 100)}%` : "—");
  const tiles = [
    {
      label: "Notifications on",
      val: `${e.notifications_on || 0} of ${people}`,
      sub: `${pct(e.notifications_on || 0)} of people get a phone alert when a friend's photo waits`,
      title: "People with phone notifications turned on, on at least one device.",
    },
    {
      label: "Home-screen app",
      val: `${e.homescreen_30d || 0} of ${people}`,
      sub: `${pct(e.homescreen_30d || 0)} opened FrameHub from their home screen in the last 30 days`,
      title: "People who opened FrameHub as an installed app (Add to Home Screen) at least once in 30 days.",
    },
    {
      label: "In-app browsers",
      val: `${e.inapp_30d || 0} of ${people}`,
      sub: `${e.inapp_without_notifications_30d || 0} of them have no notifications · last 30 days`,
      title: "People who opened FrameHub inside Messenger, Facebook, Instagram or similar, where notifications and Add to Home Screen don't work.",
    },
  ];
  for (const c of tiles) {
    const div = document.createElement("div");
    div.className = "obs-kpi";
    div.title = c.title;
    const lbl = document.createElement("div");
    lbl.className = "obs-kpi-label";
    lbl.textContent = c.label;
    const val = document.createElement("div");
    val.className = "obs-kpi-val";
    val.textContent = c.val;
    const sub = document.createElement("div");
    sub.className = "obs-kpi-sub";
    sub.textContent = c.sub;
    div.append(lbl, val, sub);
    wrap.appendChild(div);
  }
}

// The line at the top of Health: green when all is well, otherwise what needs a look.
function renderHealthChecks(ops) {
  const checks = ops?.checks || [];
  const bad = checks.some((c) => c.level === "bad");
  $("#obsRuntimeSummary").textContent = !checks.length
    ? "Everything looks good"
    : `${checks.length} thing${checks.length === 1 ? " needs" : "s need"} a look`;
  $("#obsHealthDot").className = `obs-live-dot${bad ? " bad" : checks.length ? " warn" : ""}`;
  const box = $("#obsChecks");
  box.textContent = "";
  box.classList.toggle("hidden", !checks.length);
  for (const c of checks) {
    const row = document.createElement("div");
    row.className = "obs-check";
    const dot = Object.assign(document.createElement("span"), { className: `obs-live-dot ${c.level}` });
    dot.setAttribute("aria-hidden", "true");
    const txt = document.createElement("div");
    txt.className = "obs-check-text";
    txt.append(
      Object.assign(document.createElement("strong"), { textContent: c.title }),
      Object.assign(document.createElement("span"), { textContent: c.detail }),
    );
    row.append(dot, txt);
    if (c.tab && ADMIN_TABS.includes(c.tab)) {
      row.appendChild(makeBtn("See frames", "link-btn", () => {
        fleetUi.filter = "attention";
        setAdminTab(c.tab);
        renderAdminFleet(state.adminData?.frames || []);
      }));
    }
    box.appendChild(row);
  }
}

function renderOpsLog(box, rows, emptyText) {
  if (!box) return;
  box.textContent = "";
  if (!rows?.length) {
    box.appendChild(Object.assign(document.createElement("p"), { className: "obs-errors-empty", textContent: emptyText }));
    return;
  }
  for (const r of rows) {
    const row = document.createElement("div");
    row.className = `obs-log-row ${r.kind}`;
    row.append(
      Object.assign(document.createElement("span"), { className: "obs-log-what", textContent: r.n > 1 ? `${r.what} · ${r.n} times` : r.what }),
      Object.assign(document.createElement("span"), { className: "obs-log-meta", textContent: [r.actor, fmtNoteTime(r.at)].filter(Boolean).join(" · ") }),
    );
    box.appendChild(row);
  }
}

let lastObsData = null;
function renderObservabilityDashboard(data) {
  lastObsData = data;
  const live = data.live || {};
  const db = data.db || {};
  const ver = data.version || {};

  renderHealthChecks(data.ops);
  renderOpsLog($("#obsAdminLog"), data.ops?.admin_log, "Nothing yet. Changes to people, circles, frames and invites show up here.");
  renderOpsLog($("#obsServerLog"), data.ops?.server_log, "Nothing yet.");
  $("#obsUptimePill").textContent = `Up ${fmtUptime(live.uptime_seconds)}`;
  $("#obsMemPill").textContent = `Memory ${live.process_rss_bytes ? fmtBytes(live.process_rss_bytes) : "—"}`;
  $("#obsCommitPill").textContent = `Version ${(ver.commit || "dev").slice(0, 7)}`;
  $("#obsSinceNote").textContent = `Counts below are since the server last restarted, ${fmtUptime(live.uptime_seconds)} ago, unless they say otherwise.`;

  const totalReq = live.requests_total || 0;
  const errReq = (live.status_4xx || 0) + (live.status_5xx || 0);
  const okPct = totalReq ? (((totalReq - errReq) / totalReq) * 100).toFixed(1) : "100.0";
  const secBlocks = (live.rate_limited_total || 0) + (live.csrf_blocked_total || 0) + (live.auth_failures_total || 0);
  const totalDisk = (db.db_file_bytes || 0) + (db.total_media_disk_bytes || 0);
  const syncTotal = (live.device_manifest_syncs_total || 0) + (live.device_photo_downloads_total || 0) + (live.device_telemetry_pings_total || 0);

  const push = data.ops?.notifications_7d || {};
  const appr = data.ops?.approvals || {};
  const kpiWrap = $("#obsGoldenKpis");
  kpiWrap.textContent = "";
  const cards = [
    {
      label: "Requests",
      val: String(totalReq),
      sub: `${okPct}% worked · ${live.status_5xx || 0} server errors · ${live.status_4xx || 0} turned away`,
      tone: (live.status_5xx || 0) > 0 ? "warn" : "ok",
      title: "Every page, photo, and frame request the server answered. \"Turned away\" means a bad link, a missing login, or a blocked request.",
    },
    {
      label: "Response time",
      val: `${live.latency_p95_ms || 0} ms`,
      sub: `Most are ${live.latency_p50_ms || 0} ms · slowest 1% ${live.latency_p99_ms || 0} ms`,
      tone: (live.latency_p95_ms || 0) > 800 ? "warn" : "",
      title: "95% of requests finished within this time.",
    },
    {
      label: "Blocked requests",
      val: String(secBlocks),
      sub: `${live.auth_failures_total || 0} bad login · ${live.rate_limited_total || 0} too fast · ${live.csrf_blocked_total || 0} cross-site`,
      tone: secBlocks > 15 ? "warn" : "",
      title: "Requests the server refused on purpose: a missing or expired login, someone sending requests too fast, or another website trying to act as you.",
    },
    {
      label: "Photos processed",
      val: String(live.dither_jobs_total || 0),
      sub: `About ${live.dither_avg_ms || 0} ms each · ${fmtBytes(live.bytes_eink_gz_total || 0)} ready for frames`,
      tone: "",
      title: "Photos converted into e-ink colors for the frames.",
    },
    {
      label: "Frame check-ins",
      val: String(syncTotal),
      sub: `${db.online_frames || 0} of ${db.total_frames || 0} frames online · ${live.device_ota_downloads_total || 0} firmware updates`,
      tone: "",
      title: "Times frames woke up to fetch photos or report battery and Wi-Fi.",
    },
    {
      label: "Storage used",
      val: fmtBytes(totalDisk),
      sub: `${data.ops?.disk ? `${fmtBytes(data.ops.disk.free_bytes)} free on the server · ` : ""}${db.total_photos || 0} photos · database ${fmtBytes(db.db_file_bytes || 0)}`,
      tone: "",
      title: "Disk space for photos plus the database, and what's left on the server's disk.",
    },
    {
      label: "Notifications, 7 days",
      val: String(push.sent || 0),
      sub: `sent · ${push.failed || 0} failed · ${push.gone || 0} to phones that turned them off`,
      tone: (push.failed || 0) > (push.sent || 0) / 3 ? "warn" : "",
      title: "Phone notifications handed to Apple, Google and others. Kept across restarts. A phone can still silence them after that.",
    },
    {
      label: "Photos awaiting an OK",
      val: String(appr.waiting || 0),
      sub: `${appr.waiting && appr.oldest_at ? `oldest sent ${fleetAgo(appr.oldest_at)} · ` : ""}${appr.expired_unanswered_7d || 0} expired unanswered in 7 days`,
      tone: "",
      title: "Photos friends sent that nobody has approved or declined yet, across all frames. Only the count, never the photos.",
    },
  ];
  for (const c of cards) {
    const div = document.createElement("div");
    div.className = `obs-kpi ${c.tone}`;
    if (c.title) div.title = c.title;
    const lbl = document.createElement("div");
    lbl.className = "obs-kpi-label";
    lbl.textContent = c.label;
    const val = document.createElement("div");
    val.className = "obs-kpi-val";
    val.textContent = c.val;
    const sub = document.createElement("div");
    sub.className = "obs-kpi-sub";
    sub.textContent = c.sub;
    div.append(lbl, val, sub);
    kpiWrap.appendChild(div);
  }

  renderAdoptionKpis(data.engagement);
  renderTrafficChart(live.timeline_60m || []);
  renderActivityChart(db.daily_activity_7d || []);

  renderClientErrors(data.client_errors);

  // Routes performance table
  const rBody = $("#obsRoutesBody");
  rBody.textContent = "";
  for (const r of (live.routes || []).slice(0, 12)) {
    const tr = document.createElement("tr");
    const tdRoute = document.createElement("td");
    const code = document.createElement("code");
    code.className = "obs-route-code";
    code.textContent = r.route;
    tdRoute.appendChild(code);

    const tdHits = document.createElement("td");
    tdHits.textContent = String(r.requests);

    const tdErr = document.createElement("td");
    tdErr.textContent = String(r.errors);
    if (r.errors > 0) tdErr.style.color = "var(--danger)";

    const tdLat = document.createElement("td");
    tdLat.textContent = `${r.avg_ms} / ${r.max_ms} ms`;

    tr.append(tdRoute, tdHits, tdErr, tdLat);
    rBody.appendChild(tr);
  }

  // Live security & system event feed
  const feed = $("#obsEventFeed");
  feed.textContent = "";
  const events = live.recent_events || [];
  if (!events.length) {
    const p = document.createElement("p");
    p.className = "field-hint";
    p.style.margin = "8px 0";
    p.textContent = "No notable security, error, or device sync events yet since server start.";
    feed.appendChild(p);
  } else {
    for (const ev of events) {
      const row = document.createElement("div");
      row.className = "obs-event-row";

      const ts = document.createElement("span");
      ts.className = "obs-ev-time";
      ts.textContent = new Date(ev.ts).toLocaleTimeString([], { hour12: false });

      const tag = document.createElement("span");
      tag.className = `obs-ev-tag ${ev.category}`;
      tag.textContent = ev.category;

      const det = document.createElement("span");
      det.className = "obs-ev-detail";
      const o = ev.origin;
      det.title = o ? [o.path, o.ip, o.agent].filter(Boolean).join(" — ") : `${ev.route} — ${ev.detail}`;
      det.textContent = o ? `${ev.detail} ${o.path}` : `${ev.detail} (${ev.route})`;
      if (o) {
        const who = document.createElement("span");
        who.className = "obs-ev-origin";
        const where = o.via === "home" ? "Home network" : o.country ? `${countryName(o.country)}` : "Internet";
        who.textContent = [where, o.agent, o.ip].filter(Boolean).join(" · ");
        det.appendChild(who);
      }

      const code = document.createElement("span");
      code.className = "obs-ev-status";
      code.textContent = String(ev.status);

      row.append(ts, tag, det, code);
      feed.appendChild(row);
    }
  }
}

// ---------- Argus-Style Usage Diary (Admin-only client collector + floating Note button) ----------

const diary = {
  on: false,
  status: null,
  events: [],
  filter: "",
  queue: [],
  flushTimer: null,
  currentPage: "",
  pageSince: null,
  seenErrors: new Set(),
  watchersBound: false,
};

function diaryViewport() {
  return `${window.innerWidth}x${window.innerHeight}`;
}

function diaryCurrentPage() {
  if (!$("#adminModal")?.classList.contains("hidden")) {
    const activeTab = $(".admin-sub-btn.active")?.dataset?.adminTab || "fleet";
    return `admin:${activeTab}`;
  }
  if (!$("#uploadModal")?.classList.contains("hidden")) {
    return crop.editingPhoto ? "modal:edit-photo" : state.batchFiles.length > 1 ? "modal:batch-upload" : "modal:upload";
  }
  if (!$("#tourModal")?.classList.contains("hidden")) return "modal:tour";
  if (!$("#lightboxModal")?.classList.contains("hidden")) return "modal:lightbox";
  if (!$("#settingsDrawer")?.classList.contains("hidden")) return "drawer:settings";
  if (!$("#notesDrawer")?.classList.contains("hidden")) return "drawer:notes";
  if (!$("#friendsModal")?.classList.contains("hidden")) return "modal:friends";
  if (!$("#flashModal")?.classList.contains("hidden")) return "modal:flash-usb";
  if (!$("#adoptModal")?.classList.contains("hidden")) return "modal:adopt";
  if (!$("#newFrameModal")?.classList.contains("hidden")) return "modal:new-frame";
  if (state.activeView === "home") return "home";
  const f = activeFrame();
  return f ? `gallery:${f.slug}` : "gallery:empty";
}

function diaryRecord(kind, fields = {}) {
  if (!diary.on || !isAdminUser()) return;
  diary.queue.push({
    kind,
    page: fields.page || diaryCurrentPage(),
    name: fields.name || diaryViewport(),
    outcome: fields.outcome || "",
    ms: fields.ms != null ? Math.max(0, Math.round(fields.ms)) : null,
    detail: String(fields.detail || "").slice(0, 2000),
  });
  // Notes are flushed by their submit handler, which waits for the result.
  if (diary.queue.length >= 25 && kind !== "note") {
    diaryFlush(false);
  } else if (!diary.flushTimer) {
    diary.flushTimer = setTimeout(() => diaryFlush(false), 5000);
  }
}

function diaryFlush(leaving = false) {
  clearTimeout(diary.flushTimer);
  diary.flushTimer = null;
  if (!diary.on || !isAdminUser() || !diary.queue.length) return Promise.resolve(true);
  const batch = diary.queue.splice(0, 50);
  // Resolves true when saved. On failure the batch goes back in the queue (bounded).
  const requeue = () => {
    diary.queue.unshift(...batch);
    if (diary.queue.length > 200) diary.queue.length = 200;
    return false;
  };
  return fetch("/api/usage/events", {
    method: "POST",
    keepalive: leaving,
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ events: batch }),
  })
    .then((res) => (res.ok ? true : requeue()))
    .catch(requeue);
}

function diaryTrackScreenChange() {
  if (!diary.on) return;
  const next = diaryCurrentPage();
  if (diary.currentPage && diary.currentPage !== next && diary.pageSince != null) {
    const dwell = Date.now() - diary.pageSince;
    if (dwell >= 300) {
      diaryRecord("page", { page: diary.currentPage, name: diaryViewport(), ms: dwell });
    }
  }
  diary.currentPage = next;
  diary.pageSince = document.visibilityState === "visible" ? Date.now() : null;
  if (!$("#diaryNoteForm")?.classList.contains("hidden")) {
    // Only write when it changes: the page watcher sees every write and would loop.
    const ctx = `${next} · ${diaryViewport()}`;
    if ($("#diaryNoteCtx").textContent !== ctx) $("#diaryNoteCtx").textContent = ctx;
  }
}

function setDiaryEnabled(on) {
  diary.on = Boolean(on) && isAdminUser();
  document.body.classList.toggle("diary-active", diary.on);
  $("#diaryNoteWrap")?.classList.toggle("hidden", !diary.on);
  if (!diary.on) {
    diary.queue = [];
    diary.pageSince = null;
    $("#diaryNoteForm")?.classList.add("hidden");
    return;
  }
  diary.currentPage = diaryCurrentPage();
  diary.pageSince = document.visibilityState === "visible" ? Date.now() : null;
  bindDiaryWatchersOnce();
}

function bindDiaryWatchersOnce() {
  if (diary.watchersBound) return;
  diary.watchersBound = true;

  // Dwell time tracking: pause when hidden, flush with keepalive on tab close
  const onVis = () => {
    if (!diary.on) return;
    if (document.visibilityState === "visible") {
      diary.currentPage = diaryCurrentPage();
      diary.pageSince = Date.now();
    } else {
      if (diary.pageSince != null && diary.currentPage) {
        diaryRecord("page", { page: diary.currentPage, name: diaryViewport(), ms: Date.now() - diary.pageSince });
      }
      diary.pageSince = null;
      diaryFlush(true);
    }
  };
  document.addEventListener("visibilitychange", onVis);
  window.addEventListener("pagehide", onVis);

  // Detect modal/screen transitions + visible error banners ([role="alert"], .alert-banner)
  let obsPending = null;
  const obs = new MutationObserver(() => {
    if (!diary.on || obsPending) return;
    obsPending = setTimeout(() => {
      obsPending = null;
      diaryTrackScreenChange();
      for (const el of document.querySelectorAll('[role="alert"], .alert-banner:not(.hidden)')) {
        if (el.closest(".hidden") || el.dataset.infoBanner === "true") continue;
        const text = (el.textContent || "").trim();
        if (!text) continue;
        const key = `${diaryCurrentPage()}|${text}`;
        if (!diary.seenErrors.has(key)) {
          diary.seenErrors.add(key);
          diaryRecord("error", { detail: text });
        }
      }
    }, 300);
  });
  obs.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ["class"] });

  // Uncaught JS errors & unhandled promise rejections
  window.addEventListener("error", (e) => {
    if (!diary.on) return;
    diaryRecord("error", { name: "js_error", detail: `${e.message || "Script error"} (${e.filename || ""}:${e.lineno || 0})` });
  });
  window.addEventListener("unhandledrejection", (e) => {
    if (!diary.on) return;
    const msg = e.reason?.message || String(e.reason || "Unhandled rejection");
    diaryRecord("error", { name: "promise_rejection", detail: msg });
  });
}

async function initAdminUsageDiary() {
  if (!isAdminUser()) return;
  try {
    const st = await api("/api/usage");
    diary.status = st;
    setDiaryEnabled(Boolean(st.on));
  } catch (_) {}
}

function fmtDiaryDate(unixSec) {
  if (!unixSec) return "—";
  return new Date(unixSec * 1000).toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

async function refreshUsageDiary() {
  if (!isAdminUser()) return;
  try {
    await diaryFlush(false);
    const kindQ = diary.filter ? `&kind=${encodeURIComponent(diary.filter)}` : "";
    const data = await api(`/api/usage/events?limit=250${kindQ}`);
    diary.status = data.status;
    diary.events = data.events || [];
    setDiaryEnabled(Boolean(data.status?.on));
    renderUsageDiary();
  } catch (err) {
    toast(err.message);
  }
}

function renderUsageDiary() {
  const v = diary.status;
  if (!v) return;
  const badge = $("#diaryStateBadge");
  badge.className = `obs-status-badge ${v.on ? "online" : "unpaired"}`;
  badge.textContent = v.on ? "Recording" : "Off";

  const left = v.on && v.until ? Math.max(1, Math.ceil((v.until - Date.now() / 1000) / 86400)) : 0;
  const summary = $("#diarySummaryLine");
  if (v.on) {
    summary.textContent = `On since ${fmtDiaryDate(v.started)} · ${left} day${left === 1 ? "" : "s"} left (until ${fmtDiaryDate(v.until)}) · ${v.entries} entries, ${v.notes} notes, ${v.errors} errors.`;
  } else if (v.until) {
    summary.textContent = `Off since ${fmtDiaryDate(v.until)} · ${v.entries} entries kept until ${fmtDiaryDate(v.forget_at)}.`;
  } else {
    summary.textContent = `Off by default — turn it on for ${v.days || 21} days to log screens, actions, errors & quick notes.`;
  }

  $("#diaryToggleBtn").textContent = v.on ? "Turn off" : `Keep a diary for ${v.days || 21} days`;
  $("#diaryDownloadBtn").classList.toggle("hidden", !(v.entries > 0));
  $("#diaryCopyMdBtn").classList.toggle("hidden", !(v.entries > 0));
  $("#diaryDeleteBtn").classList.toggle("hidden", !(v.entries > 0));
  $("#diaryTokenBtn").textContent = v.token ? "Make a new read token" : "Make a read token";

  const list = $("#diaryEntriesList");
  list.textContent = "";
  if (!diary.events.length) {
    const p = document.createElement("p");
    p.className = "field-hint";
    p.style.margin = "8px 0";
    p.textContent = v.on
      ? "Diary is active — browse around or tap the bottom-right Note button to log your first finding."
      : "No entries recorded yet.";
    list.appendChild(p);
    return;
  }

  for (const ev of diary.events) {
    const row = document.createElement("div");
    row.className = "obs-event-row";

    const ts = document.createElement("span");
    ts.className = "obs-ev-time";
    ts.textContent = new Date(ev.at * 1000).toLocaleTimeString([], { hour12: false });

    const tag = document.createElement("span");
    tag.className = `obs-ev-tag ${ev.kind}`;
    tag.textContent = ev.kind;

    const det = document.createElement("span");
    det.className = "obs-ev-detail";
    const parts = [];
    if (ev.page) parts.push(`[${ev.page}]`);
    if (ev.name && ev.kind !== "note") parts.push(ev.name);
    if (ev.detail) parts.push(ev.detail);
    else if (ev.kind === "page" && ev.ms != null) parts.push(`viewed ${(ev.ms / 1000).toFixed(1)}s`);
    det.textContent = parts.join(" · ") || ev.kind;

    const right = document.createElement("span");
    right.className = "obs-ev-status";
    right.textContent = ev.outcome || (ev.ms != null ? `${ev.ms}ms` : "");

    row.append(ts, tag, det, right);
    list.appendChild(row);
  }
}

function buildDiaryMarkdownSummary(events) {
  const notes = events.filter((e) => e.kind === "note");
  const errors = events.filter((e) => e.kind === "error" || (e.kind === "action" && Number(e.outcome) >= 400));
  const lines = [`# FrameHub Usage Diary (${new Date().toISOString().slice(0, 10)})`, ""];
  lines.push(`- **Total entries:** ${events.length} (${notes.length} notes, ${errors.length} errors)`);
  if (notes.length) {
    lines.push("", "## Notes");
    for (const n of notes) {
      const t = new Date(n.at * 1000).toISOString().slice(11, 19);
      lines.push(`- \`${t}\` **[${n.page || "app"}]** (${n.name || ""}): ${n.detail}`);
    }
  }
  if (errors.length) {
    lines.push("", "## Errors & Failed Actions");
    for (const e of errors.slice(0, 40)) {
      const t = new Date(e.at * 1000).toISOString().slice(11, 19);
      lines.push(`- \`${t}\` **[${e.page || "app"}]** ${e.name} ${e.outcome} — ${e.detail || "(no detail)"}`);
    }
  }
  return lines.join("\n");
}

async function refreshAdminConsole() {
  try {
    const data = await api("/api/admin/overview");
    state.adminData = data;
    renderAdminKpis(data.stats);
    renderAdminFleet(data.frames);
    loadFleetHealth();
    renderAdminUsers(data.users, data.frames, data.circles || []);
    renderAdminInvites(data.invites || []);
    renderAdminCircles(data.circles || []);
    renderAdminPresets(data.wifi_presets);
  } catch (err) {
    toast(err.message);
  }
}

// ---------- Admin: Frames ----------
const fleetUi = { filter: "all", health: {}, open: null, detail: null, range: "charge" };

function fleetAgo(iso) {
  return fmtRelative(iso).replace(/^Synced /, "");
}

function fleetIsOnline(f) {
  if (!f.last_seen_at) return false;
  const maxSecs = Math.max((f.refresh_hours || 24) * 3600 * 2, 36 * 3600);
  return (Date.now() - new Date(f.last_seen_at).getTime()) / 1000 <= maxSecs;
}

// Battery health from the server: anything here deserves a look.
const BATTERY_ODD = new Set(["fast_drain", "sudden_drop", "low"]);
function batteryOdd(f) {
  return BATTERY_ODD.has(fleetUi.health?.[f.id]?.battery?.status);
}

// Short line under the battery % ("~9 weeks left · 1%/day", "Plugged in", "Learning…").
function batteryLine(b) {
  if (!b || b.status === "unknown") return "";
  if (b.status === "learning") return "Learning…";
  return b.summary || "";
}

const FLEET_FILTERS = [
  ["all", "All", () => true],
  ["online", "Online", (f) => fleetIsOnline(f)],
  ["attention", "Needs attention", (f) => Boolean(f.last_seen_at) && (!fleetIsOnline(f) || (f.battery_pct != null && f.battery_pct <= 20) || batteryOdd(f))],
  ["unpaired", "Not set up", (f) => !f.last_seen_at],
  ["adoptable", "Claimable", (f) => Boolean(f.adoptable)],
  ["nsfw", "18+", (f) => Boolean(f.is_nsfw)],
];

function renderAdminKpis(s) {
  const wrap = $("#adminKpis");
  wrap.textContent = "";
  const frames = state.adminData?.frames || [];
  for (const [key, label, test] of FLEET_FILTERS) {
    const n = frames.filter(test).length;
    if (key !== "all" && key !== "online" && key !== fleetUi.filter && n === 0) continue;
    const b = document.createElement("button");
    b.type = "button";
    b.className = `fleet-filter${fleetUi.filter === key ? " active" : ""}${key === "attention" && n ? " warn" : ""}`;
    b.setAttribute("aria-pressed", fleetUi.filter === key ? "true" : "false");
    const num = document.createElement("span");
    num.className = "fleet-filter-n";
    num.textContent = String(n);
    b.append(document.createTextNode(label + " "), num);
    b.addEventListener("click", () => {
      fleetUi.filter = fleetUi.filter === key ? "all" : key;
      renderAdminKpis(s);
      renderAdminFleet(state.adminData?.frames || []);
    });
    wrap.appendChild(b);
  }
  const foot = $("#adminFleetFoot");
  if (foot && s) foot.textContent = `${s.total_users} people · latest firmware v${s.latest_firmware}. Frames update themselves at their next check-in.`;
}

function wifiWord(rssi) {
  if (rssi == null) return null;
  return rssi >= -60 ? "Strong" : rssi >= -72 ? "Good" : rssi >= -82 ? "Fair" : "Weak";
}

async function fleetSetAdoptable(f, on) {
  const res = await api(`/api/admin/frames/${f.id}/adoptable`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(on ? { adoptable: true, regenerate: true } : { adoptable: false }),
  });
  toast(on ? `${f.name} can be claimed with code ${res.frame.adoption_code}` : `${f.name} can no longer be claimed`);
  await refreshAdminConsole();
  await loadFrames(true);
}

async function fleetToggleWatch(f, on) {
  try {
    await adminApi(`/api/admin/frames/${f.id}/watch`, "PUT", { watch: on });
    toast(on ? `You'll get a notification if ${f.name} goes quiet` : `No more quiet alerts for ${f.name}`);
    await loadFleetHealth();
  } catch (err) {
    toast(err.message);
  }
}

async function fleetToggleNsfw(f) {
  await api(`/api/frames/${f.id}`, {
    method: "PATCH",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ is_nsfw: !f.is_nsfw }),
  });
  toast(!f.is_nsfw ? `${f.name} is marked 18+` : `${f.name} is no longer marked 18+`);
  await refreshAdminConsole();
  await loadFrames(true);
}

function fleetMenu(f) {
  const h = fleetUi.health[f.id] || {};
  return rowMenu(
    [
      f.adoptable
        ? { label: "Copy claim code", run: async () => { await navigator.clipboard?.writeText(f.adoption_code); toast(`Copied claim code ${f.adoption_code}`); } }
        : { label: "Make claimable", run: () => fleetSetAdoptable(f, true) },
      ...(f.adoptable ? [{ label: "Stop claim code", run: () => fleetSetAdoptable(f, false) }] : []),
      { label: f.is_nsfw ? "Unmark 18+" : "Mark as 18+", run: () => fleetToggleNsfw(f) },
      { label: h.watch_offline ? "Stop alerting me if it goes quiet" : "Alert me if it goes quiet", run: () => fleetToggleWatch(f, !h.watch_offline) },
    ],
    `More options for ${f.name}`,
  );
}

function fleetRow(f, latestFw) {
  const h = fleetUi.health[f.id] || {};
  const online = fleetIsOnline(f);
  const lowBatt = f.battery_pct != null && f.battery_pct <= 20;
  const row = document.createElement("div");
  row.className = "fleet-row";

  const dot = document.createElement("span");
  dot.className = `fleet-dot ${!f.last_seen_at ? "idle" : online ? "ok" : "late"}`;
  dot.title = !f.last_seen_at ? "Not set up yet" : online ? "Checking in on schedule" : "Hasn't checked in when expected";

  const main = document.createElement("div");
  main.className = "fleet-main";
  const nm = document.createElement("div");
  nm.className = "fleet-name";
  const open = document.createElement("button");
  open.type = "button";
  open.className = "fleet-open";
  open.dataset.frame = f.id;
  open.textContent = f.name;
  nm.appendChild(open);
  // The whole row opens the frame; its own buttons keep doing their own thing.
  row.addEventListener("click", (e) => {
    if (e.target.closest("button:not(.fleet-open), .row-menu")) return;
    openFramePage(f.id);
  });
  if (f.is_nsfw) {
    const t = document.createElement("span");
    t.className = "fleet-tag";
    t.textContent = "18+";
    nm.appendChild(t);
  }
  if (f.adoptable && f.adoption_code) {
    const code = document.createElement("button");
    code.type = "button";
    code.className = "claim-code-pill";
    code.textContent = f.adoption_code;
    code.title = "Copy claim code";
    code.addEventListener("click", () => {
      navigator.clipboard?.writeText(f.adoption_code);
      toast(`Copied claim code ${f.adoption_code}`);
    });
    nm.appendChild(code);
  }
  const sub = document.createElement("div");
  sub.className = "fleet-sub";
  sub.textContent = [f.subtitle, f.board_name || f.display_name].filter(Boolean).join(" · ");
  if ((fleetUi.health[f.id] || {}).watch_offline) {
    const w = document.createElement("span");
    w.className = "fleet-watch";
    w.textContent = "Alerts on";
    w.title = "You'll get a notification if this frame stops checking in";
    nm.appendChild(w);
  }
  main.append(nm, sub);

  const cell = (cls, label, text, extra) => {
    const c = document.createElement("div");
    c.className = `fleet-cell ${cls}`;
    const l = document.createElement("span");
    l.className = "fleet-cell-l";
    l.textContent = label;
    const v = document.createElement("span");
    v.className = "fleet-cell-v";
    v.textContent = text;
    c.append(l, v);
    if (extra) c.appendChild(extra);
    return c;
  };

  const seen = cell("c-seen", "Checked in", f.last_seen_at ? fleetAgo(f.last_seen_at) : "Never");
  if (f.last_seen_at && !online) seen.classList.add("warn");
  const batt = cell("c-batt", "Battery", f.battery_pct != null ? `${f.battery_pct}%` : "—", h.history?.length ? createBatterySparkline(h.history) : null);
  if (lowBatt || BATTERY_ODD.has(h.battery?.status)) batt.classList.add("warn");
  const bLine = batteryLine(h.battery);
  if (bLine) {
    const sm = document.createElement("span");
    sm.className = "fleet-cell-sub";
    sm.textContent = bLine;
    batt.querySelector(".fleet-cell-v").after(sm);
  }
  const ww = wifiWord(h.rssi);
  const wifi = cell("c-wifi", "Wi-Fi", ww || "—");
  if (ww === "Weak") wifi.classList.add("warn");
  if (h.rssi != null) wifi.title = `${h.rssi} dBm`;
  const fwTxt = f.firmware_version ? `v${f.firmware_version}` : "—";
  const fw = cell("c-fw", "Firmware", fwTxt);
  if (f.firmware_version && latestFw && f.firmware_version !== latestFw) {
    fw.querySelector(".fleet-cell-v").textContent = `${fwTxt} → v${latestFw}`;
    fw.title = "Updates itself at the next check-in";
  }
  const mem = cell("c-mem", "People", String(f.member_count || 0));

  const menu = fleetMenu(f);
  // Phones: one quiet summary line instead of columns.
  const meta = document.createElement("div");
  meta.className = "fleet-meta";
  const bits = [f.last_seen_at ? `Checked in ${fleetAgo(f.last_seen_at)}` : "Not set up yet"];
  if (f.battery_pct != null) bits.push(BATTERY_ODD.has(h.battery?.status) ? `${f.battery_pct}% · ${bLine}` : h.battery?.days_left != null ? `${f.battery_pct}%, ${bLine.split(" · ")[0]}` : `${f.battery_pct}%`);
  if (ww) bits.push(`Wi-Fi ${ww.toLowerCase()}`);
  if (f.firmware_version) bits.push(fw.querySelector(".fleet-cell-v").textContent);
  meta.textContent = bits.join(" · ");
  if ((f.last_seen_at && !online) || lowBatt || ww === "Weak" || BATTERY_ODD.has(h.battery?.status)) meta.classList.add("warn");
  row.append(dot, main, seen, batt, wifi, fw, mem, menu, meta);
  return row;
}

function renderAdminFleet(frames) {
  if (fleetUi.open) renderFramePage();
  const list = $("#adminFleetBody");
  list.textContent = "";
  const q = ($("#adminFleetSearch")?.value || "").trim().toLowerCase();
  const test = (FLEET_FILTERS.find(([k]) => k === fleetUi.filter) || FLEET_FILTERS[0])[2];
  const all = frames || [];
  const filtered = all.filter((f) => {
    if (!test(f)) return false;
    if (q) {
      const hay = `${f.name} ${f.subtitle || ""} ${f.slug || ""} ${f.display_name || ""} ${f.adoption_code || ""}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });
  // Problems first, then by name.
  const rank = (f) => (!f.last_seen_at ? 2 : !fleetIsOnline(f) || (f.battery_pct != null && f.battery_pct <= 20) || batteryOdd(f) ? 0 : 1);
  filtered.sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name));
  const countEl = $("#adminFleetCount");
  if (countEl) countEl.textContent = filtered.length === all.length ? `${all.length} frame${all.length === 1 ? "" : "s"}` : `${filtered.length} of ${all.length}`;
  if (!filtered.length) {
    const p = document.createElement("p");
    p.className = "fleet-empty";
    p.textContent = q ? `No frames match "${$("#adminFleetSearch").value.trim()}".` : "No frames here.";
    list.appendChild(p);
    return;
  }
  const head = document.createElement("div");
  head.className = "fleet-row fleet-head";
  head.setAttribute("aria-hidden", "true");
  for (const t of ["", "Frame", "Checked in", "Battery", "Wi-Fi", "Firmware", "People", ""]) {
    const c = document.createElement("span");
    c.textContent = t;
    head.appendChild(c);
  }
  list.appendChild(head);
  const latest = state.adminData?.stats?.latest_firmware;
  for (const f of filtered) list.appendChild(fleetRow(f, latest));
}

async function loadFleetHealth() {
  try {
    const data = await api("/api/admin/metrics");
    latestMetricsData = data;
    fleetUi.health = Object.fromEntries((data.db?.frame_health || []).map((h) => [h.id, h]));
    // Don't yank an open ⋯ menu out from under someone.
    if (state.adminData && !$("#adminTabFleet .row-menu-list:not(.hidden)")) renderAdminFleet(state.adminData.frames || []);
  } catch (_) {}
}

// ---------- Admin: one frame's page ----------
const WAKE_WORDS = { timer: "Scheduled photo", checkin: "Check-in", key: "Button pressed", boot: "Restarted", usb: "Plugged in" };

function mk(tag, cls, text) {
  const el = document.createElement(tag);
  if (cls) el.className = cls;
  if (text != null) el.textContent = text;
  return el;
}

const fmtDay = (t) => new Date(t).toLocaleDateString(undefined, { month: "short", day: "numeric" });
const fmtDayTime = (t) => new Date(t).toLocaleString(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });

function daysInWords(d) {
  const n = (v, unit) => `${v} ${unit}${v === 1 ? "" : "s"}`;
  if (d >= 90) return n(Math.round(d / 30), "month");
  if (d >= 14) return n(Math.round(d / 7), "week");
  return n(Math.max(1, Math.round(d)), "day");
}

function every(minutes) {
  if (minutes < 60) return `Every ${minutes} minutes`;
  const h = minutes / 60;
  return h === 1 ? "Every hour" : h === 24 ? "Once a day" : `Every ${h} hours`;
}

async function openFramePage(id) {
  fleetUi.open = id;
  fleetUi.detail = null;
  fleetUi.range = "charge";
  $("#fleetListView").classList.add("hidden");
  $("#framePage").classList.remove("hidden");
  $("#adminModal").scrollTop = 0;
  window.history.replaceState({}, "", `/?admin=fleet&frame=${encodeURIComponent(id)}`);
  renderFramePage();
  $("#framePage .fp-back")?.focus({ preventScroll: true });
  await loadFramePage();
}

function closeFramePage() {
  const id = fleetUi.open;
  fleetUi.open = null;
  fleetUi.detail = null;
  $("#framePage").classList.add("hidden");
  $("#framePage").textContent = "";
  $("#fleetListView").classList.remove("hidden");
  return id;
}

async function loadFramePage() {
  const id = fleetUi.open;
  if (!id) return;
  try {
    const d = await api(`/api/admin/frames/${encodeURIComponent(id)}/insights`);
    // They may have gone back, or opened another frame, while this was loading.
    if (fleetUi.open !== id) return;
    fleetUi.detail = d;
    renderFramePage();
  } catch (err) {
    if (fleetUi.open !== id) return;
    if (!fleetUi.detail) $("#framePage .fp-body")?.replaceChildren(mk("p", "fp-note", "Couldn't load this frame's history. Go back and try again."));
  }
}

// Headline and explanation for the battery card, in plain words.
function batteryStory(f, b) {
  const pct = f.battery_pct;
  if (!b || b.status === "unknown" || pct == null) return ["No battery readings yet", "They start once the frame checks in."];
  if (b.status === "charging") return [`Plugged in, at ${pct}%`, "It isn't running on its battery right now."];
  if (pct <= b.low_pct) return ["Time to charge", `It's down to ${pct}%.`];
  if (b.pct_per_day == null) return [`${pct}% left`, "Still learning how fast it drains. That takes a day or two on battery."];
  const when = fmtDay(Date.now() + b.days_left * 86400000);
  const odd = b.status === "fast_drain" ? " That's much faster than normal." : b.status === "sudden_drop" ? ` It also dropped suddenly ${fleetAgo(b.sudden_drop_at)}.` : "";
  return [
    `About ${daysInWords(b.days_left)} until it needs charging`,
    `At ${pct}% and using about ${b.pct_per_day}% a day. It should reach ${b.low_pct}% around ${when}.${odd}`,
  ];
}

// A line over time with a reading on hover, touch or arrow keys. Drawn at its real width so text keeps its size.
function timeChart(box, { points, from, to, lo, hi, height, left, grid, ticks, label, tip, decorate }) {
  box.textContent = "";
  const W = Math.max(240, Math.floor(box.clientWidth));
  const [right, top, bottom] = [12, 14, 26];
  const x = (t) => left + ((t - from) / Math.max(1, to - from)) * (W - left - right);
  const y = (v) => top + ((hi - Math.max(lo, Math.min(hi, v))) / (hi - lo)) * (height - top - bottom);
  const svg = createSvgEl("svg", { viewBox: `0 0 ${W} ${height}`, class: "fp-chart", role: "img", tabindex: "0", "aria-label": label });
  const text = (tx, ty, str, anchor, cls = "") => {
    const t = createSvgEl("text", { x: tx, y: ty, "text-anchor": anchor, class: cls });
    t.textContent = str;
    svg.appendChild(t);
  };
  for (const [v, name] of grid) {
    svg.appendChild(createSvgEl("line", { x1: left, x2: W - right, y1: y(v), y2: y(v), class: "fp-grid" }));
    text(left - 8, y(v) + 4, name, "end");
  }
  for (let i = 0; i <= ticks; i++) {
    const t = from + ((to - from) * i) / ticks;
    text(x(t), height - 6, fmtDay(t), i === 0 ? "start" : i === ticks ? "end" : "middle");
  }
  svg.appendChild(createSvgEl("polyline", { points: points.map((p) => `${x(p[0]).toFixed(1)},${y(p[1]).toFixed(1)}`).join(" "), class: "fp-line" }));
  decorate?.({ svg, x, y, W, right, text });
  const last = points[points.length - 1];
  svg.appendChild(createSvgEl("circle", { cx: x(last[0]), cy: y(last[1]), r: 5, class: "fp-dot" }));
  const cross = createSvgEl("line", { y1: top, y2: height - bottom, class: "fp-cross hidden" });
  const mark = createSvgEl("circle", { r: 4, class: "fp-dot hidden" });
  svg.append(cross, mark);
  const bubble = mk("div", "fp-tip hidden");
  bubble.setAttribute("aria-live", "polite");
  let at = points.length - 1;
  const show = (i) => {
    at = i;
    const [t, v] = points[i];
    for (const [k, val] of [["x1", x(t)], ["x2", x(t)]]) cross.setAttribute(k, val);
    mark.setAttribute("cx", x(t));
    mark.setAttribute("cy", y(v));
    bubble.replaceChildren(mk("strong", "", tip(v)), mk("span", "", fmtDayTime(t)));
    for (const el of [cross, mark, bubble]) el.classList.remove("hidden");
    bubble.style.left = `${Math.max(60, Math.min(W - 60, x(t)))}px`;
  };
  const hide = () => [cross, mark, bubble].forEach((el) => el.classList.add("hidden"));
  svg.addEventListener("pointermove", (e) => {
    const r = svg.getBoundingClientRect();
    const px = ((e.clientX - r.left) / r.width) * W;
    let best = 0;
    points.forEach((p, i) => {
      if (Math.abs(x(p[0]) - px) < Math.abs(x(points[best][0]) - px)) best = i;
    });
    show(best);
  });
  svg.addEventListener("pointerleave", hide);
  svg.addEventListener("blur", hide);
  svg.addEventListener("keydown", (e) => {
    const step = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
    if (!step) return;
    e.preventDefault();
    show(Math.max(0, Math.min(points.length - 1, at + step)));
  });
  box.append(svg, bubble);
}

function drawFrameCharts() {
  const d = fleetUi.detail;
  if (!d || !fleetUi.open) return;
  const b = d.battery;
  const toPoints = (list) => (list || []).map(([t, v]) => [new Date(t).getTime(), v]);
  const all = toPoints(d.battery_points);
  const box = $("#fpBattery");
  if (box) {
    const since = fleetUi.range === "charge" && b.last_charged_at ? new Date(b.last_charged_at).getTime() : 0;
    const pts = all.filter((p) => p[0] >= since);
    if (pts.length < 2) {
      box.replaceChildren(mk("p", "fp-note", "The chart starts after a few more check-ins."));
    } else {
      const last = pts[pts.length - 1];
      const forecast = fleetUi.range === "charge" && b.status !== "charging" && b.days_left > 0 ? last[0] + b.days_left * 86400000 : null;
      const to = forecast ? forecast + (forecast - pts[0][0]) * 0.05 : last[0];
      timeChart(box, {
        points: pts, from: pts[0][0], to, lo: 0, hi: 100, height: box.clientWidth < 520 ? 210 : 240, left: 44,
        grid: [[0, "0%"], [50, "50%"], [100, "100%"]],
        ticks: box.clientWidth < 520 ? 2 : 5,
        label: `Battery level from ${fmtDay(pts[0][0])} to ${fmtDay(last[0])}, now ${last[1]}%`,
        tip: (v) => `${v}%`,
        decorate: ({ svg, x, y, W, right, text }) => {
          svg.appendChild(createSvgEl("line", { x1: 44, x2: W - right, y1: y(b.low_pct), y2: y(b.low_pct), class: "fp-low" }));
          text(50, y(b.low_pct) - 6, `Time to charge (${b.low_pct}%)`, "start");
          if (!forecast) return;
          svg.appendChild(createSvgEl("line", { x1: x(last[0]), y1: y(last[1]), x2: x(forecast), y2: y(b.low_pct), class: "fp-ahead" }));
          svg.appendChild(createSvgEl("circle", { cx: x(forecast), cy: y(b.low_pct), r: 4, class: "fp-goal" }));
          // Only label where the words have room to sit clear of the lines.
          if (x(last[0]) < W - 110) text(x(last[0]) + 9, y(last[1]) - 7, `Now ${last[1]}%`, "start", "strong");
          if (x(forecast) - x(last[0]) > 120 && last[1] - b.low_pct > 25) text(x(forecast), y(b.low_pct) + 18, fmtDay(forecast), "end", "strong");
        },
      });
    }
  }
  const wbox = $("#fpWifi");
  const wifi = toPoints(d.wifi_points);
  if (wbox && wifi.length >= 2) {
    timeChart(wbox, {
      points: wifi, from: wifi[0][0], to: wifi[wifi.length - 1][0], lo: -92, hi: -35, height: 130, left: 52,
      grid: [[-50, "Strong"], [-68, "Good"], [-86, "Weak"]], ticks: 1,
      label: `Wi-Fi signal over the last 7 days, now ${wifiWord(wifi[wifi.length - 1][1])}`,
      tip: (v) => `${wifiWord(v)} (${v} dBm)`,
    });
  } else if (wbox) {
    wbox.replaceChildren(mk("p", "fp-note", "Not enough check-ins this week to draw a chart."));
  }
}

function renderFramePage() {
  const page = $("#framePage");
  const f = (state.adminData?.frames || []).find((x) => x.id === fleetUi.open);
  if (!f) {
    // A saved link to a frame that's gone: fall back to the list.
    if (state.adminData) setAdminTab("fleet");
    return;
  }
  const hadFocus = page.contains(document.activeElement) ? document.activeElement.dataset.fp : null;
  const d = fleetUi.detail;
  const online = fleetIsOnline(f);
  page.textContent = "";

  const back = mk("button", "fp-back", "‹ All frames");
  back.type = "button";
  back.dataset.fp = "back";
  back.addEventListener("click", () => {
    const id = closeFramePage();
    setAdminTab("fleet");
    renderAdminFleet(state.adminData?.frames || []);
    [...$$("#adminFleetBody .fleet-open")].find((b) => b.dataset.frame === id)?.focus();
  });
  const top = mk("div", "fp-top");
  top.append(mk("span", `fleet-dot ${!f.last_seen_at ? "idle" : online ? "ok" : "late"}`), mk("h3", "", f.name), fleetMenu(f));
  const seen = !f.last_seen_at ? "Not set up yet" : `${online ? "Online" : "Hasn't checked in when expected"} · last check-in ${fleetAgo(f.last_seen_at)}`;
  const body = mk("div", "fp-body");
  page.append(back, top, mk("p", "fp-sub", seen), body);
  if (!d) {
    body.appendChild(mk("p", "fp-note", "Loading…"));
    return;
  }

  const card = (title, note) => {
    const c = mk("section", "fp-card");
    c.appendChild(mk("h4", "", title));
    if (note) c.appendChild(mk("p", "fp-note", note));
    return c;
  };
  const b = d.battery;

  const bat = card("Battery");
  const [headline, story] = batteryStory(f, b);
  const words = mk("div");
  words.append(bat.firstChild, mk("div", "fp-hero", headline), mk("p", "fp-note", story));
  const head = mk("div", "fp-head");
  head.appendChild(words);
  bat.appendChild(head);
  if (d.battery_points.length) {
    const seg = mk("div", "fp-seg");
    seg.setAttribute("role", "group");
    seg.setAttribute("aria-label", "Chart range");
    for (const [key, name] of [["charge", "This charge"], ["all", "90 days"]]) {
      const s = mk("button", fleetUi.range === key ? "on" : "", name);
      s.type = "button";
      s.dataset.fp = key;
      s.setAttribute("aria-pressed", fleetUi.range === key ? "true" : "false");
      s.addEventListener("click", () => {
        fleetUi.range = key;
        renderFramePage();
      });
      seg.appendChild(s);
    }
    head.appendChild(seg);
    const chart = mk("div", "fp-plot");
    chart.id = "fpBattery";
    const stats = mk("div", "fp-stats");
    for (const [l, v] of [
      ["Uses per day", b.pct_per_day != null ? `${b.pct_per_day}%` : "Not sure yet"],
      ["Last charged", b.last_charged_at ? fmtDay(b.last_charged_at) : "Not seen yet"],
      ["Wakes per day", b.wakes_per_day != null ? String(b.wakes_per_day) : "Not sure yet"],
      ["Voltage", f.battery_mv ? `${(f.battery_mv / 1000).toFixed(2)} V` : "—"],
    ]) {
      const s = mk("div");
      s.append(mk("div", "fp-l", l), mk("div", "fp-v", v));
      stats.appendChild(s);
    }
    bat.append(chart, stats);
  }
  body.appendChild(bat);

  const awake = card("What keeps it awake", "Time awake over the last 7 days");
  const groups = [["Screen redraws", d.awake_redraw], ["Quick checks, no redraw", d.awake_quick]];
  const most = Math.max(...groups.map(([, g]) => g.secs));
  if (!most) awake.lastChild.textContent = "Nothing recorded in the last 7 days.";
  else {
    for (const [name, g] of groups) {
      const line = mk("div", "fp-bl");
      line.append(mk("span", "", `${name} (${g.n})`), mk("span", "", g.secs < 60 ? `${g.secs} sec` : `${(g.secs / 60).toFixed(1)} min`));
      const bar = mk("div", "fp-bar");
      bar.style.width = `${g.secs ? Math.max(2, (g.secs / most) * 100) : 0}%`;
      awake.append(line, bar);
    }
  }
  const lastWifi = d.wifi_points[d.wifi_points.length - 1]?.[1];
  const wifi = card("Wi-Fi signal", lastWifi != null ? `${wifiWord(lastWifi)} at the last check-in (${lastWifi} dBm)` : null);
  const wplot = mk("div", "fp-plot");
  wplot.id = "fpWifi";
  wifi.appendChild(wplot);

  const recent = card("Recent check-ins", d.recent.length ? null : "None yet.");
  if (d.recent.length) {
    const table = mk("table", "fp-table");
    const row = (cells, tag) => {
      const tr = mk("tr");
      cells.forEach((c, i) => tr.appendChild(mk(tag, i === 4 ? "fp-wide" : "", c)));
      return tr;
    };
    table.appendChild(row(["When", "Why", "Battery", "Wi-Fi", "Awake"], "th"));
    for (const r of d.recent) {
      table.appendChild(row([fmtDayTime(r.at), WAKE_WORDS[r.why] || "—", r.battery_pct != null ? `${r.battery_pct}%` : "—", wifiWord(r.rssi) || "—", r.awake_ms ? `${Math.round(r.awake_ms / 1000)} s` : "—"], "td"));
    }
    recent.appendChild(table);
  }

  const details = card("Details");
  const latest = state.adminData?.stats?.latest_firmware;
  const bad = Object.entries(d.power?.bad_resets || {}).map(([k, n]) => `${n} ${k}`);
  const gap = d.longest_gap_hours;
  for (const [l, v] of [
    ["Firmware", !f.firmware_version ? "—" : f.firmware_version === latest ? `v${f.firmware_version} (latest)` : `v${f.firmware_version} → v${latest} at its next check-in`],
    ["New photo", every((f.refresh_hours || 24) * 60)],
    ["Checks in between", f.checkin_minutes ? every(f.checkin_minutes) : "Off"],
    ["Photos on the frame", String(f.cached_count ?? 0)],
    ["Longest gap this week", gap == null ? "No check-ins this week" : gap < 1 ? "Under an hour" : `${Math.round(gap)} hour${Math.round(gap) === 1 ? "" : "s"}`],
    ["Unexpected restarts", bad.length ? `${bad.join(", ")} this week` : "None this week"],
  ]) {
    const kv = mk("div", "fp-kv");
    kv.append(mk("span", "", l), mk("span", "", v));
    details.appendChild(kv);
  }
  const grid = mk("div", "fp-two");
  grid.append(awake, wifi, recent, details);
  body.appendChild(grid);
  drawFrameCharts();
  if (hadFocus) page.querySelector(`[data-fp="${hadFocus}"]`)?.focus({ preventScroll: true });
}

let fpResizeTimer = null;
window.addEventListener("resize", () => {
  clearTimeout(fpResizeTimer);
  fpResizeTimer = setTimeout(drawFrameCharts, 150);
});

// ---------- Admin: People ----------
const peopleUi = { circle: "all", open: null, openCircle: null, inviteHow: "link", inviteCircle: "" };

function adminApi(url, method, body) {
  return api(url, { method, headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
}

function lastSeenText(u) {
  if (!u.is_active) return "Account turned off";
  if (!u.last_login_at && !u.google_sub) return "Hasn't signed in yet";
  return u.last_login_at ? `Last signed in ${fmtRelative(u.last_login_at).replace(/^Synced /, "")}` : "Signed in";
}

function chip(label, on, onClick, extraCls = "") {
  const b = document.createElement("button");
  b.type = "button";
  b.className = `toggle-chip${on ? " on" : ""} ${extraCls}`.trim();
  b.setAttribute("aria-pressed", on ? "true" : "false");
  b.textContent = label;
  b.addEventListener("click", onClick);
  return b;
}

function renderAdminUsers(users, frames, circles = []) {
  const wrap = $("#adminUsersList");
  wrap.textContent = "";

  // Circle filter chips
  const chipsEl = $("#adminUserCircleChips");
  chipsEl.textContent = "";
  const counts = { all: users.length, none: users.filter((u) => !(u.circles || []).length).length };
  for (const c of circles) counts[c.id] = users.filter((u) => (u.circles || []).some((x) => x.id === c.id)).length;
  const opts = [["all", "Everyone"], ...circles.map((c) => [c.id, c.name]), ["none", "No circle"]];
  for (const [key, label] of opts) {
    if (key === "none" && !counts.none) continue;
    const b = document.createElement("button");
    b.type = "button";
    b.className = `fleet-filter${peopleUi.circle === key ? " active" : ""}`;
    b.setAttribute("aria-pressed", peopleUi.circle === key ? "true" : "false");
    const n = document.createElement("span");
    n.className = "fleet-filter-n";
    n.textContent = String(counts[key] || 0);
    b.append(document.createTextNode(label + " "), n);
    b.addEventListener("click", () => {
      peopleUi.circle = key;
      renderAdminUsers(users, frames, circles);
    });
    chipsEl.appendChild(b);
  }

  const q = ($("#adminUserSearch")?.value || "").trim().toLowerCase();
  const filtered = users.filter((u) => {
    const uc = u.circles || [];
    if (peopleUi.circle === "none" && uc.length) return false;
    if (!["all", "none"].includes(peopleUi.circle) && !uc.some((c) => c.id === peopleUi.circle)) return false;
    if (q) {
      const hay = `${u.name || ""} ${u.email || ""} ${(u.frames || []).map((m) => m.frame_name).join(" ")}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });
  $("#adminUsersCount").textContent = filtered.length === users.length ? `${users.length} ${users.length === 1 ? "person" : "people"}` : `${filtered.length} of ${users.length} people`;
  if (!filtered.length) {
    const p = document.createElement("p");
    p.className = "fleet-empty";
    p.textContent = users.length ? "No one matches." : "No one here yet. Invite someone to get started.";
    wrap.appendChild(p);
    return;
  }
  for (const u of filtered) wrap.appendChild(personAdminRow(u, frames, circles));
}

function personAdminRow(u, frames, circles) {
  const item = document.createElement("div");
  item.className = `pa-item${peopleUi.open === u.id ? " open" : ""}${u.is_active ? "" : " off"}`;
  const head = document.createElement("button");
  head.type = "button";
  head.className = "pa-row";
  head.setAttribute("aria-expanded", peopleUi.open === u.id ? "true" : "false");
  const av = makeAvatarEl(u.name, u.email, u.avatar_url);
  av.classList.add("pa-avatar");
  const main = document.createElement("span");
  main.className = "pa-main";
  const nm = document.createElement("span");
  nm.className = "pa-name";
  nm.textContent = u.name || u.email;
  if (u.role === "admin") {
    const t = document.createElement("span");
    t.className = "pa-tag";
    t.textContent = "Admin";
    nm.appendChild(t);
  }
  if (!u.is_active) {
    const t = document.createElement("span");
    t.className = "pa-tag off";
    t.textContent = "Off";
    nm.appendChild(t);
  }
  const sub = document.createElement("span");
  sub.className = "pa-sub";
  const nFrames = (u.frames || []).length;
  sub.textContent = [(u.circles || []).map((c) => c.name).join(", ") || "No circle", nFrames ? `${nFrames} frame${nFrames === 1 ? "" : "s"}` : null, lastSeenText(u)].filter(Boolean).join(" · ");
  main.append(nm, sub);
  const chev = document.createElement("span");
  chev.className = "pa-chev";
  chev.setAttribute("aria-hidden", "true");
  chev.textContent = "›";
  head.append(av, main, chev);
  head.addEventListener("click", () => {
    peopleUi.open = peopleUi.open === u.id ? null : u.id;
    const d = state.adminData || {};
    renderAdminUsers(d.users || [], d.frames || [], d.circles || []);
  });
  item.appendChild(head);
  if (peopleUi.open === u.id) item.appendChild(personAdminDetail(u, frames, circles));
  return item;
}

function personAdminDetail(u, frames, circles) {
  const box = document.createElement("div");
  box.className = "pa-detail";
  const first = (u.name || u.email).split(" ")[0];
  const sec = (title, hint) => {
    const s = document.createElement("div");
    s.className = "pa-sec";
    const h = document.createElement("div");
    h.className = "pa-sec-h";
    h.textContent = title;
    s.appendChild(h);
    if (hint) {
      const p = document.createElement("p");
      p.className = "pa-sec-hint";
      p.textContent = hint;
      s.appendChild(p);
    }
    box.appendChild(s);
    return s;
  };

  const email = document.createElement("p");
  email.className = "pa-email";
  email.textContent = u.email;
  box.appendChild(email);

  // Circles
  const cs = sec("Circles", "Who they can find and friend.");
  const cWrap = document.createElement("div");
  cWrap.className = "chip-row";
  const ids = new Set((u.circles || []).map((c) => c.id));
  for (const c of circles) {
    cWrap.appendChild(chip(c.name, ids.has(c.id), async () => {
      ids.has(c.id) ? ids.delete(c.id) : ids.add(c.id);
      try {
        await adminApi(`/api/admin/users/${u.id}/circles`, "PUT", { circle_ids: [...ids] });
        toast(`Updated ${first}'s circles`);
        await refreshAdminConsole();
      } catch (err) {
        toast(err.message);
      }
    }));
  }
  if (!circles.length) cWrap.textContent = "No circles yet.";
  cs.appendChild(cWrap);

  // Frames
  const fs = sec("Frames", "Owner: full control. Editor: add photos. Viewer: look only.");
  const assigned = new Map((u.frames || []).map((m) => [m.frame_id, m.role]));
  const save = async (msg) => {
    try {
      await adminApi(`/api/admin/users/${u.id}/frames`, "PUT", { memberships: [...assigned].map(([frame_id, role]) => ({ frame_id, role })) });
      toast(msg);
      await refreshAdminConsole();
    } catch (err) {
      toast(err.message);
    }
  };
  for (const f of frames.filter((x) => assigned.has(x.id))) {
    const r = document.createElement("div");
    r.className = "pa-frame";
    const n = document.createElement("span");
    n.className = "pa-frame-name";
    n.textContent = f.name;
    const seg = document.createElement("div");
    seg.className = "segmented pa-role";
    seg.setAttribute("role", "radiogroup");
    seg.setAttribute("aria-label", `${first}'s role on ${f.name}`);
    for (const [v, t] of [["owner", "Owner"], ["editor", "Editor"], ["viewer", "Viewer"]]) {
      const b = document.createElement("button");
      b.type = "button";
      b.className = `seg-btn${assigned.get(f.id) === v ? " active" : ""}`;
      b.setAttribute("role", "radio");
      b.setAttribute("aria-checked", assigned.get(f.id) === v ? "true" : "false");
      b.textContent = t;
      b.addEventListener("click", () => {
        if (assigned.get(f.id) === v) return;
        assigned.set(f.id, v);
        save(`${first} is now ${t.toLowerCase()} of ${f.name}`);
      });
      seg.appendChild(b);
    }
    const x = document.createElement("button");
    x.type = "button";
    x.className = "fx-x";
    x.setAttribute("aria-label", `Take away ${first}'s access to ${f.name}`);
    x.textContent = "✕";
    x.addEventListener("click", () => {
      assigned.delete(f.id);
      save(`${first} no longer has ${f.name}`);
    });
    r.append(n, seg, x);
    fs.appendChild(r);
  }
  const free = frames.filter((x) => !assigned.has(x.id));
  if (free.length) {
    const sel = document.createElement("select");
    sel.className = "pa-grant";
    sel.setAttribute("aria-label", `Give ${first} a frame`);
    sel.add(new Option("+ Give them a frame…", ""));
    for (const f of free) sel.add(new Option(f.name, f.id));
    sel.addEventListener("change", () => {
      if (!sel.value) return;
      const f = free.find((x) => x.id === sel.value);
      assigned.set(sel.value, "editor");
      save(`${first} can now add photos to ${f?.name || "the frame"}`);
    });
    fs.appendChild(sel);
  } else if (!assigned.size) {
    fs.appendChild(Object.assign(document.createElement("p"), { className: "pa-sec-hint", textContent: "No frames yet." }));
  }

  // Friends features
  const ss = sec("Friends features");
  const lab = document.createElement("label");
  lab.className = "checkbox-inline";
  const cb = document.createElement("input");
  cb.type = "checkbox";
  cb.checked = u.social_enabled !== false;
  cb.addEventListener("change", async () => {
    try {
      await adminApi(`/api/admin/users/${u.id}`, "PATCH", { social_enabled: cb.checked });
      toast(cb.checked ? `${first} can use friends features` : `Friends features are off for ${first}`);
      await refreshAdminConsole();
    } catch (err) {
      toast(err.message);
    }
  });
  lab.append(cb, Object.assign(document.createElement("span"), { textContent: "Can add friends, leave notes, and send photos to friends' frames" }));
  ss.appendChild(lab);

  // Danger zone
  const ds = sec("Account");
  const acts = document.createElement("div");
  acts.className = "pa-danger";
  const isSelf = state.user && state.user.id === u.id;
  const adminBtn = document.createElement("button");
  adminBtn.type = "button";
  adminBtn.className = "btn-secondary btn-sm";
  adminBtn.textContent = u.role === "admin" ? "Remove admin" : "Make admin";
  adminBtn.disabled = isSelf;
  if (isSelf) adminBtn.title = "You can't change your own admin role";
  adminBtn.addEventListener("click", async () => {
    const toAdmin = u.role !== "admin";
    if (toAdmin && !confirm(`Make ${u.name || u.email} an admin? Admins can see and change everything here.`)) return;
    try {
      await adminApi(`/api/admin/users/${u.id}`, "PATCH", { role: toAdmin ? "admin" : "user" });
      toast(toAdmin ? `${first} is now an admin` : `${first} is no longer an admin`);
      await refreshAdminConsole();
    } catch (err) {
      toast(err.message);
    }
  });
  const offBtn = document.createElement("button");
  offBtn.type = "button";
  offBtn.className = u.is_active ? "btn-danger-ghost btn-sm" : "btn-secondary btn-sm";
  offBtn.textContent = u.is_active ? "Turn off account" : "Turn account back on";
  offBtn.disabled = isSelf;
  offBtn.addEventListener("click", async () => {
    if (u.is_active && !confirm(`Turn off ${u.name || u.email}'s account? They won't be able to sign in until you turn it back on. Nothing is deleted.`)) return;
    try {
      await adminApi(`/api/admin/users/${u.id}`, "PATCH", { is_active: !u.is_active });
      toast(u.is_active ? `${first}'s account is off` : `${first}'s account is back on`);
      await refreshAdminConsole();
    } catch (err) {
      toast(err.message);
    }
  });
  acts.append(adminBtn, offBtn);
  ds.appendChild(acts);
  return box;
}

// ----- Invite someone (one flow for links and Google emails) -----
function openInvitePanel() {
  const panel = $("#invitePanel");
  const d = state.adminData || {};
  $("#inviteForm").reset();
  $("#inviteForm").classList.remove("hidden");
  $("#inviteResult").classList.add("hidden");
  peopleUi.inviteHow = "link";
  peopleUi.inviteCircle = (d.circles || [])[0]?.id || "";
  const fSel = $("#invFrame");
  fSel.textContent = "";
  fSel.add(new Option("No frame (they can claim one later)", ""));
  for (const f of d.frames || []) fSel.add(new Option(f.name, f.id));
  renderInviteChoices();
  panel.classList.remove("hidden");
  panel.scrollIntoView({ block: "nearest" });
  if (window.matchMedia("(hover: hover)").matches) $("#invName").focus();
}

function closeInvitePanel() {
  $("#invitePanel")?.classList.add("hidden");
}

function renderInviteChoices() {
  const d = state.adminData || {};
  const wrap = $("#invCircleChips");
  wrap.textContent = "";
  for (const [id, name] of [...(d.circles || []).map((c) => [c.id, c.name]), ["", "No circle"]]) {
    const b = chip(name, peopleUi.inviteCircle === id, () => {
      peopleUi.inviteCircle = id;
      renderInviteChoices();
    });
    b.setAttribute("role", "radio");
    b.setAttribute("aria-checked", peopleUi.inviteCircle === id ? "true" : "false");
    wrap.appendChild(b);
  }
  const email = peopleUi.inviteHow === "email";
  $$(".inv-how .seg-btn").forEach((b) => {
    const on = b.dataset.how === peopleUi.inviteHow;
    b.classList.toggle("active", on);
    b.setAttribute("aria-checked", on ? "true" : "false");
  });
  $("#invEmailGroup").classList.toggle("hidden", !email);
  $("#invEmail").required = email;
  $("#invLinkOptions").classList.toggle("hidden", email);
  $("#invSubmitBtn").textContent = email ? "Add them" : "Create invite link";
}

async function submitInvite(e) {
  e.preventDefault();
  const name = $("#invName").value.trim();
  const circleIds = peopleUi.inviteCircle ? [peopleUi.inviteCircle] : [];
  const frameId = $("#invFrame").value || null;
  const msg = $("#inviteResultMsg");
  try {
    if (peopleUi.inviteHow === "email") {
      await adminApi("/api/admin/users", "POST", {
        email: $("#invEmail").value.trim(),
        name,
        role: "user",
        circle_ids: circleIds,
        frame_ids: frameId ? [frameId] : [],
      });
      msg.textContent = `${name} is all set. Tell them to open ${location.host} and sign in with Google using ${$("#invEmail").value.trim()}.`;
      $("#inviteResultLinkRow").classList.add("hidden");
    } else {
      const res = await adminApi("/api/admin/invites", "POST", {
        label: name,
        circle_id: peopleUi.inviteCircle || null,
        frame_id: frameId,
        social_enabled: $("#invSocial").checked,
        max_uses: parseInt($("#invUses").value, 10) || 1,
        expires_days: parseInt($("#invExpires").value, 10) || null,
      });
      msg.textContent = `Send this link to ${name}. They sign in with Google and they're in.`;
      $("#inviteResultUrl").value = res.url;
      $("#inviteResultLinkRow").classList.remove("hidden");
      try {
        await navigator.clipboard.writeText(res.url);
        toast("Link copied");
      } catch (_) {}
    }
    $("#inviteForm").classList.add("hidden");
    $("#inviteResult").classList.remove("hidden");
    await refreshAdminConsole();
  } catch (err) {
    toast(err.message);
  }
}

function bindInviteControls() {
  $$("[data-open-invite]").forEach((b) => b.addEventListener("click", openInvitePanel));
  $("#inviteCloseBtn")?.addEventListener("click", closeInvitePanel);
  $("#inviteCancelBtn")?.addEventListener("click", closeInvitePanel);
  $("#inviteAnotherBtn")?.addEventListener("click", openInvitePanel);
  $("#inviteForm")?.addEventListener("submit", submitInvite);
  $$(".inv-how .seg-btn").forEach((b) =>
    b.addEventListener("click", () => {
      peopleUi.inviteHow = b.dataset.how;
      renderInviteChoices();
    }),
  );
  $("#inviteResultCopyBtn")?.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText($("#inviteResultUrl").value);
      toast("Link copied");
    } catch (_) {
      $("#inviteResultUrl").select();
    }
  });
}

function renderAdminInvites(invites) {
  const wrap = $("#adminInvitesList");
  if (!wrap) return;
  wrap.textContent = "";
  if (!invites.length) {
    wrap.appendChild(Object.assign(document.createElement("p"), { className: "fleet-empty", textContent: "No invite links yet." }));
    return;
  }
  for (const inv of invites) {
    const usedUp = inv.use_count >= inv.max_uses;
    const expired = inv.expires_at && new Date(inv.expires_at) < new Date();
    const row = document.createElement("div");
    row.className = `pa-item pa-static${usedUp || expired ? " off" : ""}`;
    const r = document.createElement("div");
    r.className = "pa-row";
    const main = document.createElement("span");
    main.className = "pa-main";
    const nm = document.createElement("span");
    nm.className = "pa-name";
    nm.textContent = inv.label || "Invite link";
    if (usedUp || expired) {
      nm.appendChild(Object.assign(document.createElement("span"), { className: "pa-tag off", textContent: usedUp ? "Used" : "Expired" }));
    }
    const sub = document.createElement("span");
    sub.className = "pa-sub";
    sub.textContent = [
      inv.circle_name || "No circle",
      inv.frame_name ? `gets ${inv.frame_name}` : null,
      inv.max_uses > 1 ? `${inv.use_count} of ${inv.max_uses} used` : usedUp ? null : "not used yet",
      inv.expires_at ? (expired ? null : `expires ${new Date(inv.expires_at).toLocaleDateString()}`) : "never expires",
    ].filter(Boolean).join(" · ");
    main.append(nm, sub);
    r.appendChild(main);
    if (!usedUp && !expired) {
      const copy = document.createElement("button");
      copy.type = "button";
      copy.className = "btn-secondary btn-sm";
      copy.textContent = "Copy link";
      copy.addEventListener("click", async () => {
        try {
          await navigator.clipboard.writeText(inv.url);
          toast(`Copied the link for ${inv.label || "this invite"}`);
        } catch (err) {
          toast(err.message);
        }
      });
      r.appendChild(copy);
    }
    r.appendChild(rowMenu([{
      label: "Cancel this link",
      danger: true,
      run: async () => {
        if (!confirm(`Cancel the invite link for ${inv.label || "this person"}? Anyone who hasn't used it yet won't be able to.`)) return;
        await api(`/api/admin/invites/${inv.id}`, { method: "DELETE" });
        toast("Invite link cancelled");
        await refreshAdminConsole();
      },
    }], `More options for ${inv.label || "invite"}`));
    row.appendChild(r);
    wrap.appendChild(row);
  }
}

// What a circle's members can do together. [option, title, what it does]
const CIRCLE_OPTIONS = [
  ["allow_photos", "Send photos", "Friends can send photos to each other's frames."],
  ["allow_notes", "Leave notes", "Friends can leave notes on each other's frames."],
  ["allow_nsfw", "Photos marked NSFW", "Friends can mark a photo NSFW when they send it. It arrives blurred and always needs an OK."],
  ["show_members", "See who's in the circle", "Members show up in each other's people list. When off, they can still add each other by email."],
  ["hidden_wording", "Say “Hidden” instead of “NSFW”", "Family-friendly wording. Anyone in at least one circle with this on sees “Hidden” everywhere."],
];

function circleSummary(c) {
  const can = [c.allow_photos && "photos", c.allow_notes && "notes", c.allow_photos && c.allow_nsfw && "NSFW"].filter(Boolean);
  const n = c.member_count || 0;
  return `${n} ${n === 1 ? "person" : "people"} · ${can.length ? can.join(", ") : "no photos or notes"}`;
}

function circleAdminDetail(c) {
  const box = document.createElement("div");
  box.className = "pa-detail circle-detail";
  for (const [key, title, hint] of CIRCLE_OPTIONS) {
    const row = document.createElement("label");
    row.className = "switch-row";
    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.dataset.circleOption = key;
    cb.checked = Boolean(c[key]);
    // Marked photos are still photos: nothing to allow when sending is off.
    if (key === "allow_nsfw" && !c.allow_photos) {
      cb.disabled = true;
      cb.checked = false;
      row.classList.add("is-disabled");
    }
    const txt = document.createElement("span");
    txt.append(
      Object.assign(document.createElement("strong"), { textContent: title }),
      Object.assign(document.createElement("span"), { className: "sub", textContent: hint }),
    );
    cb.addEventListener("change", async () => {
      cb.disabled = true;
      try {
        const res = await adminApi(`/api/admin/circles/${c.id}`, "PATCH", { [key]: cb.checked });
        Object.assign(c, res.circle, { member_count: c.member_count });
        toast(`Saved for ${c.name}`);
      } catch (err) {
        toast(err.message);
      }
      renderAdminCircles(state.adminData?.circles || []);
      $(`#adminCirclesList [data-circle-option="${key}"]`)?.focus();
    });
    row.append(cb, txt);
    box.appendChild(row);
  }
  return box;
}

function renderAdminCircles(circles) {
  const wrap = $("#adminCirclesList");
  if (!wrap) return;
  wrap.textContent = "";
  if (!circles.length) {
    wrap.appendChild(Object.assign(document.createElement("p"), { className: "fleet-empty", textContent: "No circles yet." }));
    return;
  }
  const users = state.adminData?.users || [];
  for (const c of circles) {
    const members = users.filter((u) => (u.circles || []).some((x) => x.id === c.id));
    const open = peopleUi.openCircle === c.id;
    const row = document.createElement("div");
    row.className = `pa-item${open ? " open" : ""}`;
    const r = document.createElement("div");
    r.className = "pa-row circle-row";
    const main = document.createElement("button");
    main.type = "button";
    main.className = "pa-main circle-open";
    main.setAttribute("aria-expanded", open ? "true" : "false");
    main.append(
      Object.assign(document.createElement("span"), { className: "pa-name", textContent: c.name }),
      Object.assign(document.createElement("span"), { className: "pa-sub", textContent: circleSummary(c) }),
    );
    main.addEventListener("click", () => {
      peopleUi.openCircle = open ? null : c.id;
      renderAdminCircles(circles);
    });
    const faces = document.createElement("span");
    faces.className = "avatar-stack pa-faces";
    for (const m of members.slice(0, 5)) faces.appendChild(makeAvatarEl(m.name, m.email, m.avatar_url));
    if (members.length > 5) faces.appendChild(Object.assign(document.createElement("span"), { className: "pa-more", textContent: `+${members.length - 5}` }));
    const chev = Object.assign(document.createElement("span"), { className: "pa-chev", textContent: "›" });
    chev.setAttribute("aria-hidden", "true");
    r.append(main, faces, rowMenu([
      {
        label: "See people",
        run: () => {
          peopleUi.circle = c.id;
          setAdminTab("users");
          const d = state.adminData || {};
          renderAdminUsers(d.users || [], d.frames || [], d.circles || []);
        },
      },
      {
        label: "Rename",
        run: async () => {
          const name = (prompt("New name for this circle", c.name) || "").trim();
          if (!name || name === c.name) return;
          await adminApi(`/api/admin/circles/${c.id}`, "PATCH", { name });
          toast(`Renamed to ${name}`);
          await refreshAdminConsole();
        },
      },
      {
        label: "Delete circle",
        danger: true,
        run: async () => {
          const n = c.member_count || members.length;
          if (!confirm(`Delete the ${c.name} circle?${n ? ` ${n} ${n === 1 ? "person" : "people"} will no longer be connected through it.` : ""} Their accounts and frames stay.`)) return;
          await api(`/api/admin/circles/${c.id}`, { method: "DELETE" });
          toast(`Deleted the ${c.name} circle`);
          await refreshAdminConsole();
        },
      },
    ], `More options for ${c.name}`), chev);
    chev.addEventListener("click", () => main.click());
    row.appendChild(r);
    if (open) row.appendChild(circleAdminDetail(c));
    wrap.appendChild(row);
  }
}

function renderAdminPresets(presets) {
  const wrap = $("#adminPresetsList");
  wrap.innerHTML = "";
  if (!presets.length) {
    wrap.innerHTML = `<p class="field-hint">No shared Wi-Fi presets yet. Add your home or family Wi-Fi above to reuse across frames.</p>`;
    return;
  }
  for (const p of presets) {
    const card = document.createElement("div");
    card.className = "admin-user-card";
    card.innerHTML = `
      <div class="admin-user-top">
        <div><strong class="p-lbl"></strong> · <span class="p-ssid"></span> <span class="field-hint" style="margin:0">${p.has_password ? "(AES-256-GCM encrypted)" : "(open)"}</span></div>
        <button type="button" class="btn-danger-ghost btn-sm p-del">Delete</button>
      </div>
    `;
    card.querySelector(".p-lbl").textContent = p.label;
    card.querySelector(".p-ssid").textContent = p.ssid;
    card.querySelector(".p-del").addEventListener("click", async () => {
      await api(`/api/wifi/presets/${p.id}`, { method: "DELETE" });
      toast(`Deleted Wi-Fi preset "${p.label}"`);
      await refreshAdminConsole();
    });
    wrap.appendChild(card);
  }
}

// ---------- Event Wiring ----------

function bindEvents() {
  // Primary upload triggers
  $("#openUploadBtn").addEventListener("click", () => openUploadModal());
  $("#mobileUploadBtn").addEventListener("click", () => openUploadModal());
  $("#emptyUploadBtn").addEventListener("click", () => openUploadModal());
  $("#openFlashBtn").addEventListener("click", openFlashModal);
  $("#openSettingsBtn").addEventListener("click", openSettingsDrawer);
  $("#setPower")?.addEventListener("input", updatePowerSays);
  $("#setRefreshHours")?.addEventListener("change", updatePowerSays);
  $("#renameFrameBtn").addEventListener("click", startInlineRename);
  $("#frameTitle").addEventListener("click", startInlineRename);
  $("#inlineRenameForm").addEventListener("submit", saveInlineRename);
  $("#inlineRenameCancel").addEventListener("click", cancelInlineRename);
  $("#inlineRenameInput").addEventListener("keydown", (e) => {
    if (e.key === "Escape") cancelInlineRename();
  });
  $("#usbWriteConfigBtn").addEventListener("click", writeConfigViaUsb);
  $("#usbTestSyncBtn").addEventListener("click", triggerUsbSync);
  $("#detectUsbBoardBtn")?.addEventListener("click", detectUsbBoard);
  $("#usbAutoSyncCheck")?.addEventListener("change", updateUsbSaveBtnLabel);
  $("#usbLogDownloadBtn")?.addEventListener("click", downloadUsbLog);
  $("#usbScanWifiBtn")?.addEventListener("click", scanNearbyWifiViaUsb);
  USB_SSID_IDS.forEach((idx) => {
    const el = $(`#wifiSsid${idx}`);
    el?.addEventListener("focus", () => { state.usbLastSsidInput = el.id; });
    el?.addEventListener("input", () => {
      el.dataset.userEdited = "1";
      refreshUsbPassPlaceholders();
    });
  });
  $("#toggleWifiPass1Btn")?.addEventListener("click", () => {
    const inp = $("#wifiPass1");
    const btn = $("#toggleWifiPass1Btn");
    if (!inp || !btn) return;
    const showing = inp.type === "text";
    inp.type = showing ? "password" : "text";
    btn.textContent = showing ? "Show" : "Hide";
    btn.setAttribute("aria-label", showing ? "Show password" : "Hide password");
  });
  $("#flashBoardSelect")?.addEventListener("change", async () => {
    await refreshFlashBoardStatus();
    await saveFrameBoardSelection($("#flashBoardSelect").value);
  });
  $("#openNewFrameBtn").addEventListener("click", () => {
    $("#newFrameForm").reset();
    $("#newFrameModal").classList.remove("hidden");
  });
  $("#openAdoptBtn").addEventListener("click", () => {
    $("#adoptForm").reset();
    $("#adoptModal").classList.remove("hidden");
    setTimeout(() => $("#adoptCodeInput")?.focus(), 50);
  });
  $("#navHomeBtn")?.addEventListener("click", () => openHomeView(false));
  $("#backToHomeBtn")?.addEventListener("click", () => openHomeView(false));
  $("#homeManageFriendsBtn")?.addEventListener("click", openFriendsModal);
  const addMenu = $("#homeAddFrameMenu");
  const addBtn = $("#homeAddFrameBtn");
  const setAddMenu = (open) => {
    addMenu?.classList.toggle("hidden", !open);
    addBtn?.setAttribute("aria-expanded", open ? "true" : "false");
  };
  addBtn?.addEventListener("click", (e) => {
    e.stopPropagation();
    setAddMenu(addMenu.classList.contains("hidden"));
  });
  addMenu?.addEventListener("click", () => setAddMenu(false));
  document.addEventListener("click", (e) => {
    if (addMenu && !addMenu.classList.contains("hidden") && !e.target.closest(".add-frame-wrap")) setAddMenu(false);
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      setAddMenu(false);
      closeRowMenus();
    }
  });
  document.addEventListener("click", (e) => {
    if (!e.target.closest(".row-menu")) closeRowMenus();
  });
  $("#homeAdoptBtn")?.addEventListener("click", () => {
    $("#adoptCodeInput").value = "";
    $("#adoptModal").classList.remove("hidden");
    setTimeout(() => $("#adoptCodeInput").focus(), 60);
  });
  $("#homeNewFrameBtn")?.addEventListener("click", () => {
    $("#newFrameForm").reset();
    $("#newFrameModal").classList.remove("hidden");
  });
  const openAdopt = () => {
    $("#adoptCodeInput").value = "";
    $("#adoptModal").classList.remove("hidden");
    setTimeout(() => $("#adoptCodeInput").focus(), 60);
  };
  $("#homeEmptySecondaryBtn")?.addEventListener("click", openAdopt);
  $("#homeSeeCircleBtn")?.addEventListener("click", openFriendsModal);
  $("#circleSearch")?.addEventListener("input", () => renderCircleDirectory(state.circleData));
  $("#circleHiddenToggle")?.addEventListener("change", async (e) => {
    const hidden = e.target.checked;
    try {
      await api("/api/me/social", {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ hidden_from_circle: hidden }),
      });
      if (state.circleData) state.circleData.hidden = hidden;
      toast(hidden ? "You're hidden from your circle list" : "You're visible to your circle again");
    } catch (err) {
      e.target.checked = !hidden;
      toast(err.message);
    }
  });
  $("#homeEmptyActionBtn")?.addEventListener("click", () => {
    if ($("#homeEmptyFrames")?.dataset.mode === "frameless") {
      openFriendsModal();
      return;
    }
    if (isAdminUser()) {
      $("#newFrameForm").reset();
      $("#newFrameModal").classList.remove("hidden");
    } else {
      $("#adoptCodeInput").value = "";
      $("#adoptModal").classList.remove("hidden");
      setTimeout(() => $("#adoptCodeInput").focus(), 60);
    }
  });
  $("#openAdminBtn").addEventListener("click", () => openAdminConsole("fleet"));
  $("#obsRefreshBtn")?.addEventListener("click", () => refreshObservabilityMetrics(false));
  $("#obsAutoRefresh")?.addEventListener("change", syncMetricsAutoRefresh);
  $("#obsCopyPromBtn")?.addEventListener("click", async () => {
    const url = latestMetricsData?.prometheus_url || `${window.location.origin}/metrics`;
    try {
      await navigator.clipboard.writeText(url);
      toast("Prometheus /metrics URL copied (set METRICS_TOKEN in env for Bearer scraping)");
    } catch (_) {
      toast(url);
    }
  });

  // Usage Diary controls & floating Note button (Admin-only)
  $("#diaryToggleBtn")?.addEventListener("click", async () => {
    try {
      const nextOn = !diary.status?.on;
      const st = await api("/api/usage", {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ on: nextOn, days: diary.status?.days || 21 }),
      });
      diary.status = st;
      setDiaryEnabled(Boolean(st.on));
      toast(st.on ? `Usage diary enabled for ${st.days} days — Note button active!` : "Usage diary turned off");
      await refreshUsageDiary();
    } catch (err) {
      toast(err.message);
    }
  });
  $("#diaryDownloadBtn")?.addEventListener("click", async () => {
    try {
      await diaryFlush(false);
      const data = await api("/api/usage/events?limit=20000");
      const url = URL.createObjectURL(new Blob([JSON.stringify(data, null, 2)], { type: "application/json" }));
      const a = document.createElement("a");
      a.href = url;
      a.download = `framehub-diary-${new Date().toISOString().slice(0, 10)}.json`;
      a.click();
      URL.revokeObjectURL(url);
      toast("Diary JSON downloaded");
    } catch (err) {
      toast(err.message);
    }
  });
  $("#diaryCopyMdBtn")?.addEventListener("click", async () => {
    try {
      await diaryFlush(false);
      const data = await api("/api/usage/events?limit=20000");
      const md = buildDiaryMarkdownSummary(data.events || []);
      await navigator.clipboard.writeText(md);
      toast("Markdown polish summary copied to clipboard!");
    } catch (err) {
      toast(err.message);
    }
  });
  $("#diaryTokenBtn")?.addEventListener("click", async () => {
    try {
      const res = await api("/api/usage/token", { method: "POST" });
      $("#diaryTokenVal").textContent = res.token;
      $("#diaryTokenBox").classList.remove("hidden");
      toast("Read-only diary token created (shown once)");
      await refreshUsageDiary();
    } catch (err) {
      toast(err.message);
    }
  });
  $("#diaryTokenCopyBtn")?.addEventListener("click", async () => {
    const tok = $("#diaryTokenVal").textContent.trim();
    if (!tok) return;
    try {
      await navigator.clipboard.writeText(tok);
      toast("Read token copied!");
    } catch (_) {}
  });
  $("#diaryDeleteBtn")?.addEventListener("click", async () => {
    if (!window.confirm("Delete every diary entry and revoke the read token?")) return;
    try {
      await api("/api/usage", { method: "DELETE" });
      $("#diaryTokenBox").classList.add("hidden");
      toast("Diary entries deleted & read token revoked");
      await refreshUsageDiary();
    } catch (err) {
      toast(err.message);
    }
  });
  $$("[data-diary-filter]").forEach((btn) => {
    btn.addEventListener("click", () => {
      diary.filter = btn.dataset.diaryFilter || "";
      $$("[data-diary-filter]").forEach((b) => b.classList.toggle("active", b === btn));
      refreshUsageDiary();
    });
  });
  $("#diaryNoteBtn")?.addEventListener("click", () => {
    const form = $("#diaryNoteForm");
    const opening = form.classList.contains("hidden");
    form.classList.toggle("hidden", !opening);
    if (opening) {
      $("#diaryNoteCtx").textContent = `${diaryCurrentPage()} · ${diaryViewport()}`;
      setTimeout(() => $("#diaryNoteText")?.focus(), 40);
    }
  });
  $("#diaryNoteCancelBtn")?.addEventListener("click", () => {
    $("#diaryNoteForm").classList.add("hidden");
  });
  $("#diaryNoteForm")?.addEventListener("submit", async (e) => {
    e.preventDefault();
    const txt = $("#diaryNoteText").value.trim();
    if (!txt) return;
    diaryRecord("note", { page: diaryCurrentPage(), name: diaryViewport(), detail: txt });
    if (!(await diaryFlush(false))) {
      // The text stays in the box for a retry, so don't also keep a queued copy.
      diary.queue = diary.queue.filter((ev) => !(ev.kind === "note" && ev.detail === txt.slice(0, 2000)));
      toast("Couldn't save the note. It's kept here; try again.");
      return;
    }
    $("#diaryNoteText").value = "";
    $("#diaryNoteForm").classList.add("hidden");
    const lbl = $("#diaryNoteBtnLabel");
    lbl.textContent = "Noted";
    setTimeout(() => { lbl.textContent = "Note"; }, 2200);
    if (!$("#adminTabDiary").classList.contains("hidden")) {
      refreshUsageDiary();
    }
  });
  $("#openFriendsBtn").addEventListener("click", openFriendsModal);
  $("#openNotesBtn").addEventListener("click", () => openNotesDrawer());
  $("#toggleGuestModeBtn")?.addEventListener("click", async () => {
    const f = activeFrame();
    if (!f) return;
    try {
      const next = !f.guest_mode;
      await api(`/api/frames/${f.id}`, {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ guest_mode: next }),
      });
      toast(next ? `Guest Mode on — ${sensName()} photos are off the screen` : "Guest Mode turned off");
      await loadPhotos(f.id);
    } catch (err) {
      toast(err.message);
    }
  });
  $("#toggleNsfwRevealBtn").addEventListener("click", () => {
    const f = activeFrame();
    if (!f) return;
    if (state.revealedNsfwFrames.has(f.id)) state.revealedNsfwFrames.delete(f.id);
    else state.revealedNsfwFrames.add(f.id);
    renderStage();
  });
  $("#frameSearchInput").addEventListener("input", (e) => {
    state.frameFilter = e.target.value;
    renderSidebar();
  });
  $("#adminFleetSearch")?.addEventListener("input", () => {
    if (state.adminData) renderAdminFleet(state.adminData.frames || []);
  });
  $("#adminUserSearch")?.addEventListener("input", () => {
    if (state.adminData) renderAdminUsers(state.adminData.users || [], state.adminData.frames || [], state.adminData.circles || []);
  });
  // Tapping Home or a frame in the sidebar leaves the admin page.
  $("#sidebar")?.addEventListener(
    "click",
    (e) => {
      if (e.target.closest("#navHomeBtn, .frame-nav-item") && !$("#adminModal").classList.contains("hidden")) closeModal("adminModal");
    },
    true,
  );
  $$("[data-admin-group]").forEach((btn) => {
    btn.addEventListener("click", () => setAdminTab(adminLastTab[btn.dataset.adminGroup]));
  });
  $$("[data-admin-tab]").forEach((btn) => {
    btn.addEventListener("click", () => setAdminTab(btn.dataset.adminTab));
  });
  bindInviteControls();
  $("#adminCircleForm").addEventListener("submit", async (e) => {
    e.preventDefault();
    try {
      const name = $("#circleNameInput").value.trim();
      const preset = $("#circlePreset").value;
      const res = await adminApi("/api/admin/circles", "POST", { name, preset });
      $("#adminCircleForm").reset();
      peopleUi.openCircle = res.circle?.id || null; // open it, so its options are right there
      toast(`Created circle "${name}"`);
      await refreshAdminConsole();
    } catch (err) {
      toast(err.message);
    }
  });
  $("#friendRequestForm").addEventListener("submit", async (e) => {
    e.preventDefault();
    try {
      const res = await api("/api/friends/request", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ email: $("#friendEmailInput").value.trim() }),
      });
      $("#friendRequestForm").reset();
      toast(res.message || "Friend request sent if eligible");
      await refreshFriendsModal();
    } catch (err) {
      toast(err.message);
    }
  });
  $("#noteCreateForm").addEventListener("submit", async (e) => {
    e.preventDefault();
    if (!state.notesTargetFrameId) return;
    const btn = $("#noteSubmitBtn");
    btn.disabled = true;
    try {
      const showOnScreen = $("#noteShowOnScreen").checked;
      await api(`/api/frames/${state.notesTargetFrameId}/notes`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          body: $("#noteBodyInput").value.trim(),
          show_on_screen: showOnScreen,
        }),
      });
      $("#noteBodyInput").value = "";
      toast(showOnScreen ? "Note posted & rendered onto e-ink screen!" : "Board note posted");
      await refreshNotesDrawer();
      if (state.activeView === "home") {
        await loadFrames(true);
        if (isSocialEnabled()) { await refreshFriendsBadge(); renderHomeView(); }
      } else if (state.notesTargetFrameId === state.activeFrameId) {
        await loadPhotos(state.activeFrameId);
      }
    } catch (err) {
      toast(err.message);
    } finally {
      btn.disabled = false;
    }
  });
  $("#adoptForm").addEventListener("submit", async (e) => {
    e.preventDefault();
    try {
      const res = await api("/api/frames/adopt", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ code: $("#adoptCodeInput").value.trim() }),
      });
      state.activeFrameId = res.frame.id;
      state.activeView = "frame";
      closeModal("adoptModal");
      toast(`Adopted "${res.frame.name}"!`);
      await loadFrames(true);
    } catch (err) {
      toast(err.message);
    }
  });
  $("#adminPresetForm").addEventListener("submit", async (e) => {
    e.preventDefault();
    try {
      await api("/api/wifi/presets", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          label: $("#presetLabel").value.trim(),
          ssid: $("#presetSsid").value.trim(),
          password: $("#presetPassword").value,
        }),
      });
      $("#adminPresetForm").reset();
      toast("Encrypted Wi-Fi preset saved");
      await refreshAdminConsole();
    } catch (err) {
      toast(err.message);
    }
  });

  // Mobile sidebar drawer
  $("#mobileMenuBtn").addEventListener("click", () => {
    $("#sidebar").classList.add("open");
    $("#sidebarBackdrop").classList.add("open");
  });
  $("#sidebarBackdrop").addEventListener("click", closeMobileSidebar);

  // Gallery view mode toggle
  $$(".stage-actions .seg-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.viewMode = btn.dataset.view;
      $$(".stage-actions .seg-btn").forEach((b) => b.classList.toggle("active", b === btn));
      renderStage();
    });
  });

  // Close buttons & backdrop click
  $$("[data-close]").forEach((btn) => {
    btn.addEventListener("click", () => closeModal(btn.dataset.close));
  });
  ["uploadModal", "lightboxModal", "settingsDrawer", "notesDrawer", "friendsModal", "adoptModal", "adminModal", "newFrameModal", "flashModal"].forEach((id) => {
    $(`#${id}`)?.addEventListener("click", (e) => {
      if (e.target.id === id) closeModal(id);
    });
  });
  document.addEventListener("keydown", (e) => {
    if (!$("#tourModal")?.classList.contains("hidden")) {
      if (e.key === "ArrowRight") {
        e.preventDefault();
        advanceTour(1);
        return;
      }
      if (e.key === "ArrowLeft") {
        e.preventDefault();
        advanceTour(-1);
        return;
      }
      if (e.key === "Escape") {
        endTour();
        return;
      }
    }
    if (e.key === "Escape") {
      ["uploadModal", "lightboxModal", "settingsDrawer", "notesDrawer", "friendsModal", "adoptModal", "adminModal", "newFrameModal", "flashModal", "tourModal"].forEach(closeModal);
    }
  });

  // Guided Tour & Getting Started controls
  $("#homeNotifyOnBtn")?.addEventListener("click", () => enablePush());
  $("#pendingNotifyBtn")?.addEventListener("click", () => enablePush());
  $("#homeNotifyLaterBtn")?.addEventListener("click", () => {
    try {
      localStorage.setItem(NOTIFY_SNOOZE_KEY, String(Date.now() + 30 * 86400 * 1000));
    } catch (_) {}
    renderNotifyUi();
    toast("You can turn notifications on anytime from the menu");
  });
  $("#homeInstallBtn")?.addEventListener("click", async () => {
    const p = pushUi.deferredInstall;
    if (!p) return;
    pushUi.deferredInstall = null;
    p.prompt();
    await p.userChoice.catch(() => {});
    renderNotifyUi();
  });
  $("#notifyToggleBtn")?.addEventListener("click", () => (pushUi.status === "on" ? disablePush() : enablePush()));
  $("#homeStartTourBtn")?.addEventListener("click", () => openGuidedTour(0));
  $("#frameStartTourBtn")?.addEventListener("click", () => openGuidedTour(0));
  $("#homeDismissTourBtn")?.addEventListener("click", () => markTourCompleted(true));
  $("#frameDismissTourBtn")?.addEventListener("click", () => markTourCompleted(true));
  $("#replayTourSidebarBtn")?.addEventListener("click", () => openGuidedTour(0));
  const themeBtn = $("#themeToggleBtn");
  const THEME_NAMES = { auto: "Auto", light: "Light", dark: "Dark" };
  const syncThemeBtn = () => {
    if (themeBtn && window.FrameHubTheme) themeBtn.textContent = `Theme: ${THEME_NAMES[window.FrameHubTheme.choice()]}`;
  };
  syncThemeBtn();
  themeBtn?.addEventListener("click", () => {
    if (!window.FrameHubTheme) return;
    const next = { auto: "light", light: "dark", dark: "auto" }[window.FrameHubTheme.choice()];
    window.FrameHubTheme.set(next);
  });
  document.addEventListener("framehub:theme", () => {
    syncThemeBtn();
    if (lastObsData) renderObservabilityDashboard(lastObsData);
  });
  $("#replayTourSettingsBtn")?.addEventListener("click", () => {
    closeModal("settingsDrawer");
    openGuidedTour(0);
  });
  $("#coachCloseBtn")?.addEventListener("click", () => endTour());
  $("#coachBackBtn")?.addEventListener("click", () => advanceTour(-1));
  $("#coachNextBtn")?.addEventListener("click", () => advanceTour(1));
  $("#tourModal")?.addEventListener("keydown", trapTourFocus);
  $("#setFriendPhotoMode")?.addEventListener("change", syncFriendSendersVisibility);
  $("#sensitivePhotoCheckbox")?.addEventListener("change", renderFriendDropHint);
  bindFriendRuleControls();

  // Upload dropzone & file picker
  $("#pickFileBtn").addEventListener("click", (e) => {
    e.stopPropagation();
    $("#fileInput").click();
  });
  $("#uploadDropzone").addEventListener("click", () => $("#fileInput").click());
  $("#changeImageBtn").addEventListener("click", () => $("#fileInput").click());
  $("#batchChangeBtn").addEventListener("click", () => $("#fileInput").click());
  $("#fileInput").addEventListener("change", (e) => {
    if (e.target.files?.length) handleSelectedFiles(e.target.files);
  });

  // Auth login / logout
  $("#loginForm").addEventListener("submit", async (e) => {
    e.preventDefault();
    const btn = $("#loginSubmitBtn");
    btn.disabled = true;
    try {
      await api("/api/auth/login", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ password: $("#loginPassword").value }),
      });
      $("#loginPassword").value = "";
      if ($("#signinBanner")) {
        $("#signinBanner").classList.add("hidden");
        $("#signinBanner").textContent = "";
      }
      closeModal("loginModal");
      $("#logoutBtn").classList.remove("hidden");
      // Run the full signed-in start-up (user, displays, shared photo, deep link, push).
      await initAuthAndLoad();
    } catch (err) {
      toast(err.message);
    } finally {
      btn.disabled = false;
    }
  });
  $("#logoutBtn").addEventListener("click", async () => {
    await api("/api/auth/logout", { method: "POST" });
    $("#logoutBtn").classList.add("hidden");
    $("#loginModal").classList.remove("hidden");
  });

  // Drag & drop anywhere on page
  let dragDepth = 0;
  window.addEventListener("dragenter", (e) => {
    if (e.dataTransfer?.types?.includes("Files")) {
      dragDepth++;
      $("#pageDropOverlay").classList.add("active");
    }
  });
  window.addEventListener("dragleave", () => {
    dragDepth = Math.max(0, dragDepth - 1);
    if (dragDepth === 0) $("#pageDropOverlay").classList.remove("active");
  });
  window.addEventListener("dragover", (e) => e.preventDefault());
  window.addEventListener("drop", (e) => {
    e.preventDefault();
    dragDepth = 0;
    $("#pageDropOverlay").classList.remove("active");
    if (e.dataTransfer?.files?.length) openUploadModal(e.dataTransfer.files);
  });

  // Orientation toggles, rotate, fit-mode pills & sliders
  $$(".pill-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      // A friend's frame has a fixed shape; the server would ignore any other choice.
      if (crop.friendDropTarget) {
        toast("Photos for a friend's frame match its shape");
        return;
      }
      setOrientation(btn.dataset.orient);
    });
  });
  $("#rotateLeftBtn")?.addEventListener("click", () => rotateCrop(-90));
  $("#rotateRightBtn")?.addEventListener("click", () => rotateCrop(90));
  $$(".fit-pill-btn").forEach((btn) => {
    btn.addEventListener("click", () => setFitSelection(btn.dataset.fit));
  });

  $("#zoomSlider").addEventListener("input", (e) => {
    crop.zoom = parseFloat(e.target.value);
    drawCropCanvas();
    scheduleEinkPreview();
  });
  $("#brightnessSlider").addEventListener("input", (e) => {
    crop.brightness = parseFloat(e.target.value);
    $("#valBrightness").textContent = crop.brightness.toFixed(2);
    scheduleEinkPreview();
  });
  $("#contrastSlider").addEventListener("input", (e) => {
    crop.contrast = parseFloat(e.target.value);
    $("#valContrast").textContent = crop.contrast.toFixed(2);
    scheduleEinkPreview();
  });
  $("#saturationSlider").addEventListener("input", (e) => {
    crop.saturation = parseFloat(e.target.value);
    $("#valSaturation").textContent = crop.saturation.toFixed(2);
    scheduleEinkPreview();
  });

  // Interactive pan & wheel zoom on crop canvas
  const stage = $("#cropStage");
  stage.addEventListener("pointerdown", (e) => {
    if (!crop.img) return;
    crop.dragging = true;
    crop.dragStartX = e.clientX;
    crop.dragStartY = e.clientY;
    crop.startOffX = crop.offsetX;
    crop.startOffY = crop.offsetY;
    stage.setPointerCapture(e.pointerId);
  });
  stage.addEventListener("pointermove", (e) => {
    if (!crop.dragging || !crop.img) return;
    const rect = stage.getBoundingClientRect();
    const dx = (e.clientX - crop.dragStartX) / rect.width;
    const dy = (e.clientY - crop.dragStartY) / rect.height;
    crop.offsetX = crop.startOffX - dx / crop.zoom;
    crop.offsetY = crop.startOffY - dy / crop.zoom;
    drawCropCanvas();
    scheduleEinkPreview();
  });
  stage.addEventListener("pointerup", () => {
    crop.dragging = false;
  });
  stage.addEventListener("wheel", (e) => {
    if (!crop.img) return;
    e.preventDefault();
    crop.zoom = Math.max(1, Math.min(3, crop.zoom - e.deltaY * 0.0015));
    $("#zoomSlider").value = String(crop.zoom);
    drawCropCanvas();
    scheduleEinkPreview();
  }, { passive: false });

  $("#submitUploadBtn").addEventListener("click", submitUpload);

  // Lightbox controls
  $("#lbEinkBtn").addEventListener("click", () => {
    state.lightboxMode = "eink";
    updateLightboxView();
  });
  $("#lbOrigBtn").addEventListener("click", () => {
    state.lightboxMode = "original";
    updateLightboxView();
  });
  $("#lbKeepBtn")?.addEventListener("click", () => {
    if (state.lightboxPhoto) keepPhotoPermanently(state.lightboxPhoto);
  });
  $("#lbEditBtn")?.addEventListener("click", () => {
    const p = state.lightboxPhoto;
    if (!p) return;
    closeModal("lightboxModal");
    openEditPhotoModal(p);
  });
  $("#lbPinBtn").addEventListener("click", async () => {
    if (!state.lightboxPhoto) return;
    await togglePin(state.lightboxPhoto);
    state.lightboxPhoto.pinned = !state.lightboxPhoto.pinned;
    updateLightboxView();
  });
  $("#lbDeleteBtn").addEventListener("click", () => {
    if (state.lightboxPhoto) deletePhoto(state.lightboxPhoto);
  });

  $("#addWifiRowBtn").addEventListener("click", () => {
    const list = $("#wifiNetworksList");
    if (list.children.length >= 5) return;
    list.appendChild(createWifiRow());
    renumberWifiRows();
  });

  $("#addMemberSensitive")?.addEventListener("change", updateMemberShareExplain);
  $("#shareOpenBtn")?.addEventListener("click", () => setSharePicker(true));
  $("#shareCancelBtn")?.addEventListener("click", () => setSharePicker(false));
  $("#shareBackBtn")?.addEventListener("click", () => {
    shareState.pickedId = null;
    renderSharePicker();
  });
  $("#shareSearch")?.addEventListener("input", renderSharePicker);
  $$(".share-role .seg-btn").forEach((b) =>
    b.addEventListener("click", () => {
      shareState.role = b.dataset.role;
      renderSharePicker();
    }),
  );

  $("#addMemberBtn")?.addEventListener("click", async () => {
    const f = activeFrame();
    const uid = shareState.pickedId;
    const role = shareState.role || "viewer";
    const canViewSensitive = Boolean($("#addMemberSensitive")?.checked);
    if (!f || !uid) return;
    try {
      await api(`/api/frames/${f.id}/members`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ user_id: uid, role, can_view_sensitive: canViewSensitive }),
      });
      toast(`Shared with ${sharePicked()?.name || "them"}`);
      await loadFrameMembersUi(f.id);
    } catch (err) {
      toast(err.message);
    }
  });

  // Settings drawer form
  $("#settingsForm").addEventListener("submit", async (e) => {
    e.preventDefault();
    const f = activeFrame();
    if (!f) return;
    try {
      const patchPayload = {
        name: $("#setFrameName").value.trim(),
        subtitle: $("#setFrameSubtitle").value.trim(),
        orientation: $("#setOrientation").value,
        refresh_hours: parseInt($("#setRefreshHours").value, 10),
        checkin_minutes: POWER_STEPS[parseInt($("#setPower").value, 10)] ?? 0,
        shuffle: $("#setShuffle").checked,
        guest_mode: Boolean($("#setGuestMode")?.checked),
        allow_friend_notes: $("#setAllowFriendNotes").checked,
      };
      if (isOwnerActiveFrame()) {
        if ($("#setFriendPhotoMode")) {
          patchPayload.friend_photo_mode = $("#setFriendPhotoMode").value;
        }
        if ($("#setIsNsfw")) {
          patchPayload.is_nsfw = $("#setIsNsfw").checked;
        }
      }
      if (isAdminUser()) {
        patchPayload.firmware_channel = $("#setFirmwareChannel").value;
        if ($("#setDisplayProfile")?.value) {
          patchPayload.display_profile = $("#setDisplayProfile").value;
        }
        if ($("#setBoardId")?.value) {
          patchPayload.board_id = $("#setBoardId").value;
        }
      }
      await api(`/api/frames/${f.id}`, {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(patchPayload),
      });

      const networks = [];
      $$("#wifiNetworksList .wifi-row").forEach((row) => {
        const ssid = row.querySelector(".wifi-ssid-input").value.trim();
        const passVal = row.querySelector(".wifi-pass-input").value;
        if (!ssid) return;
        const entry = { ssid };
        if (row.dataset.id) entry.id = row.dataset.id;
        // Only send password when user explicitly entered a new one; omitting preserves encrypted password
        if (passVal.length > 0) {
          entry.password = passVal;
        } else if (!row.dataset.id) {
          entry.password = "";
        }
        networks.push(entry);
      });

      const wifiChanged = wifiFormSignature() !== state.wifiFormSnapshot;
      if (wifiChanged) {
        await api(`/api/frames/${f.id}/wifi`, {
          method: "PUT",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            networks,
            allow_open_wifi: $("#setAllowOpenWifi").checked,
          }),
        });
      }

      toast(wifiChanged ? "Saved. Wi-Fi changes reach the frame at its next check-in." : "Frame settings saved");
      closeModal("settingsDrawer");
      await loadFrames(true);
    } catch (err) {
      toast(err.message);
    }
  });

  $("#copyUrlBtn").addEventListener("click", () => {
    navigator.clipboard.writeText($("#pairManifestUrl").value);
    toast("Manifest URL copied");
  });
  $("#copyTokenBtn").addEventListener("click", () => {
    navigator.clipboard.writeText($("#pairToken").value);
    toast("Bearer token copied");
  });
  $("#rotateTokenBtn").addEventListener("click", async () => {
    const f = activeFrame();
    if (!f) return;
    const res = await api(`/api/frames/${f.id}`, {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ rotate_token: true }),
    });
    $("#pairToken").value = res.frame.token;
    toast("New device token generated");
    await loadFrames(true);
  });
  $("#deleteFrameBtn").addEventListener("click", async () => {
    const f = activeFrame();
    if (!f) return;
    if (!window.confirm(`Delete "${f.name}" and all of its photos?`)) return;
    await api(`/api/frames/${f.id}`, { method: "DELETE" });
    closeModal("settingsDrawer");
    toast("Frame deleted");
    await loadFrames(false);
  });

  // Create new frame
  $("#newFrameForm").addEventListener("submit", async (e) => {
    e.preventDefault();
    try {
      const res = await api("/api/frames", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          name: $("#newFrameName").value.trim(),
          subtitle: $("#newFrameSubtitle").value.trim(),
          display_profile: $("#newFrameDisplay")?.value || "spectra6_73",
          board_id: $("#newFrameBoard")?.value || null,
          adoptable: $("#newFrameAdoptable").checked,
          is_nsfw: Boolean($("#newFrameNsfw")?.checked),
        }),
      });
      state.activeFrameId = res.frame.id;
      state.activeView = "frame";
      closeModal("newFrameModal");
      toast(
        res.frame.adoption_code
          ? `Created "${res.frame.name}" — Claim code: ${res.frame.adoption_code}`
          : `Created "${res.frame.name}"`
      );
      await loadFrames(true);
    } catch (err) {
      toast(err.message);
    }
  });
}

// ---------- Responsive Guided Onboarding Tour ----------

const tour = {
  steps: [],
  idx: 0,
  el: null,
  seq: 0,
  started: null,
};

function tourStorageKey() {
  return `framehub_tour_done_${state.user?.id || "local-admin"}`;
}

function isTourCompleted() {
  if (state.user && state.user.id !== "local-admin" && state.user.tour_completed) {
    return true;
  }
  try {
    return localStorage.getItem(tourStorageKey()) === "1";
  } catch (_) {
    return false;
  }
}

function renderGettingStartedBanners() {
  const show = !isTourCompleted();
  $("#homeGettingStarted")?.classList.toggle("hidden", !show);
  $("#frameGettingStarted")?.classList.toggle("hidden", !show);
  renderNotifyUi();
}

async function markTourCompleted(showToast = false) {
  if (state.user) state.user.tour_completed = true;
  try {
    localStorage.setItem(tourStorageKey(), "1");
  } catch (_) {}
  renderGettingStartedBanners();
  try {
    await api("/api/me/tour", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ completed: true }),
    });
  } catch (_) {}
  if (showToast) {
    toast("You can replay the App Guide anytime from the menu or Frame Setup");
  }
}

// Each step opens a real screen, spotlights one thing, and explains it in a sentence or two.
// Steps whose target isn't on screen for this person (no frames, no friends...) are skipped.
function tourPickFrame() {
  const editable = state.frames.filter((f) => f.user_role !== "viewer");
  const pool = editable.length ? editable : state.frames;
  return pool.find((f) => f.photo_count > 0) || pool[0] || null;
}

function buildTourSteps() {
  const frame = tourPickFrame();
  const social = isSocialEnabled();
  const toHome = async () => {
    if (state.activeView !== "home") openHomeView(true);
  };
  const toFrame = async () => {
    if (frame && (state.activeView !== "frame" || state.activeFrameId !== frame.id)) await openFrameView(frame.id);
  };
  const steps = [
    {
      title: "Welcome to FrameHub",
      body: "FrameHub puts your photos on e-ink picture frames. This quick tour walks you through the real app. Nothing changes while you look around.",
    },
  ];
  if (frame) {
    steps.push(
      {
        go: toHome,
        target: "#homeFramesGrid .frame-row",
        title: "Your frames",
        body: "Every frame you own shows up here. A green dot means it checked in recently. Tap a frame to open it.",
      },
      {
        go: toFrame,
        target: "#frameStatus",
        title: "What's on the frame now",
        body: "This shows the photo on the frame right now. E-ink frames sleep most of the day and wake up to fetch new photos. That's why the battery lasts for months.",
      },
      {
        go: toFrame,
        target: ["#mobileUploadBtn", "#openUploadBtn"],
        title: "Add photos",
        body: "Tap Upload to add photos to this frame. You can crop, rotate, or add a border before it's sent.",
      },
      {
        go: toFrame,
        target: "#photoGrid .photo-card",
        title: "Your album",
        body: "The frame rotates through every photo here. Want one up sooner? Tap Show next and it appears at the next check-in.",
      },
      {
        go: toFrame,
        target: "#openNotesBtn",
        title: "Notes",
        body: "Leave a short message that shows up right on the frame's screen. Friends can leave notes too.",
      },
      {
        go: toFrame,
        target: "#openSettingsBtn",
        title: "Setup",
        body: "Wi-Fi, who can see this frame, and whether friends can send photos. Friends' photos wait for your OK unless you choose to always allow them.",
      },
    );
  } else {
    steps.push({
      go: toHome,
      target: ["#homeAddFrameBtn", "#homeEmptyActionBtn"],
      title: "Add your frame",
      body: "Got a frame? Tap here and type the 6-letter code from its screen or box. No frame yet? No problem. You can still enjoy your friends' frames.",
    });
  }
  if (social) {
    steps.push(
      {
        go: toHome,
        target: "#homeFriendsGrid .friend-frame-card",
        title: "Friends' frames",
        body: "These are your friends' frames. Leave a note or send a photo. They approve it before it shows, and you never see their album.",
      },
      {
        go: toHome,
        target: ["#homeManageFriendsBtn", "#homeSeeCircleBtn"],
        title: "Find your people",
        body: "See everyone in your circle and add them as friends. Only people in your circle can find you.",
      },
    );
  }
  steps.push({
    go: toHome,
    target: ["#mobileMenuBtn", "#replayTourSidebarBtn"],
    title: "That's it!",
    body: "Want a refresher later? Open the menu and tap App Guide to replay this tour.",
    isFinal: true,
  });
  return steps;
}

function tourTargetVisible(el) {
  if (!el || !el.isConnected) return false;
  const r = el.getBoundingClientRect();
  if (r.width < 2 || r.height < 2) return false;
  const cs = getComputedStyle(el);
  return cs.visibility !== "hidden" && cs.display !== "none" && !el.closest(".hidden");
}

function tourFindTarget(sel) {
  for (const s of [].concat(sel || [])) {
    for (const el of $$(s)) if (tourTargetVisible(el)) return el;
  }
  return null;
}

async function tourWaitForTarget(sel, ms = 2500) {
  const end = Date.now() + ms;
  for (;;) {
    const el = tourFindTarget(sel);
    if (el || Date.now() > end) return el;
    await new Promise((r) => setTimeout(r, 80));
  }
}

function openGuidedTour(startIdx = 0) {
  closeMobileSidebar();
  ["uploadModal", "lightboxModal", "settingsDrawer", "notesDrawer", "friendsModal", "adoptModal"].forEach((id) => $(`#${id}`)?.classList.add("hidden"));
  tour.steps = buildTourSteps();
  tour.idx = Math.max(0, Math.min(startIdx, tour.steps.length - 1));
  tour.started = { view: state.activeView, frameId: state.activeFrameId };
  tour.seq = 0;
  $("#tourModal").classList.remove("hidden");
  document.body.classList.add("touring");
  showTourStep(1);
  diaryTrackScreenChange();
}

async function showTourStep(dir) {
  const seq = ++tour.seq;
  const card = $("#coachCard");
  card.classList.add("is-moving");
  for (;;) {
    const step = tour.steps[tour.idx];
    if (!step) return;
    if (step.go) {
      try {
        await step.go();
      } catch (_) {}
    }
    if (seq !== tour.seq) return;
    tour.el = step.target ? await tourWaitForTarget(step.target) : null;
    if (seq !== tour.seq) return;
    if (!step.target || tour.el) break;
    // Not on screen for this person: skip it in the direction they're going.
    const next = tour.idx + (dir < 0 ? -1 : 1);
    if (next < 0 || next >= tour.steps.length) break;
    tour.idx = next;
  }
  if (tour.el) tour.el.scrollIntoView({ block: "center", inline: "nearest" });
  renderTourCard();
  await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
  if (seq !== tour.seq) return;
  placeTour();
  card.classList.remove("is-moving");
  card.focus({ preventScroll: true });
}

function renderTourCard() {
  const step = tour.steps[tour.idx];
  const total = tour.steps.length;
  $("#coachStep").textContent = `${tour.idx + 1} of ${total}`;
  $("#coachTitle").textContent = step.title;
  $("#coachBody").textContent = step.body;
  const dots = $("#coachDots");
  dots.textContent = "";
  for (let i = 0; i < total; i++) {
    const d = document.createElement("span");
    if (i === tour.idx) d.className = "on";
    dots.appendChild(d);
  }
  $("#coachBackBtn").classList.toggle("hidden", tour.idx === 0);
  $("#coachNextBtn").textContent = step.isFinal
    ? state.frames.length === 0 && canAdoptFrames() ? "Add my frame" : "Done"
    : tour.idx === 0 ? "Show me around" : "Next";
  $("#tourModal").classList.toggle("no-target", !tour.el);
}

function canAdoptFrames() {
  return Boolean($("#adoptModal"));
}

// Spotlight hugs the target; the card sits beside it (desktop) or at the top/bottom edge (phone).
function placeTour() {
  const spot = $("#coachSpot");
  const card = $("#coachCard");
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const phone = vw <= 640;
  card.style.left = card.style.top = card.style.right = card.style.bottom = "";
  card.classList.toggle("phone", phone);
  card.classList.remove("at-top");
  if (!tour.el || !tour.el.isConnected) {
    spot.style.cssText = "";
    return;
  }
  const r = tour.el.getBoundingClientRect();
  const pad = 6;
  const radius = Math.min(16, parseFloat(getComputedStyle(tour.el).borderRadius) + pad || 12);
  Object.assign(spot.style, {
    left: `${r.left - pad}px`,
    top: `${r.top - pad}px`,
    width: `${r.width + pad * 2}px`,
    height: `${r.height + pad * 2}px`,
    borderRadius: `${radius}px`,
  });
  const ch = card.offsetHeight;
  const cw = card.offsetWidth;
  const gap = 14;
  if (phone) {
    // Keep the card on the opposite half from the target.
    const targetMid = r.top + r.height / 2;
    if (targetMid > vh / 2) card.classList.add("at-top");
    return;
  }
  let top;
  if (r.bottom + gap + ch <= vh - 12) top = r.bottom + gap;
  else if (r.top - gap - ch >= 12) top = r.top - gap - ch;
  else top = Math.max(12, Math.min(vh - ch - 12, r.top));
  let left = r.left + r.width / 2 - cw / 2;
  // Beside the target when it is tall and there's room on the right.
  if (top === Math.max(12, Math.min(vh - ch - 12, r.top)) && r.right + gap + cw <= vw - 12) left = r.right + gap;
  left = Math.max(12, Math.min(vw - cw - 12, left));
  card.style.left = `${left}px`;
  card.style.top = `${top}px`;
}

let tourPlaceRaf = 0;
function schedulePlaceTour() {
  if ($("#tourModal")?.classList.contains("hidden")) return;
  cancelAnimationFrame(tourPlaceRaf);
  tourPlaceRaf = requestAnimationFrame(placeTour);
}
window.addEventListener("resize", schedulePlaceTour);
window.addEventListener("scroll", schedulePlaceTour, true);

async function endTour({ completed = true, thenAdopt = false } = {}) {
  tour.seq++;
  $("#tourModal").classList.add("hidden");
  document.body.classList.remove("touring");
  tour.el = null;
  if (completed) await markTourCompleted(false);
  // Put them back where they started.
  const st = tour.started || {};
  if (st.view === "frame" && st.frameId && state.frames.some((f) => f.id === st.frameId)) {
    if (state.activeView !== "frame" || state.activeFrameId !== st.frameId) await openFrameView(st.frameId);
  } else if (state.activeView !== "home") {
    openHomeView(true);
  }
  if (thenAdopt) {
    $("#adoptModal")?.classList.remove("hidden");
    setTimeout(() => $("#adoptCodeInput")?.focus(), 60);
  }
}

async function advanceTour(delta) {
  const next = tour.idx + delta;
  if (next < 0) return;
  if (next >= tour.steps.length) {
    const adopt = state.frames.length === 0 && canAdoptFrames();
    await endTour({ completed: true, thenAdopt: adopt });
    if (!adopt) toast("Tour done. Replay it anytime from App Guide in the menu.");
    return;
  }
  tour.idx = next;
  showTourStep(delta);
}

// Keep keyboard focus inside the tour card while it's open.
function trapTourFocus(e) {
  if (e.key !== "Tab") return;
  const items = $$("#coachCard button").filter((b) => !b.classList.contains("hidden"));
  if (!items.length) return;
  const first = items[0];
  const last = items[items.length - 1];
  if (e.shiftKey && (document.activeElement === first || document.activeElement === $("#coachCard"))) {
    e.preventDefault();
    last.focus();
  } else if (!e.shiftKey && document.activeElement === last) {
    e.preventDefault();
    first.focus();
  }
}

bindEvents();
initAuthAndLoad();
