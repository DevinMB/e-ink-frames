/* FrameHub PWA Service Worker — app-shell cache, Web Share Target handoff, push notifications */
const CACHE_NAME = "framehub-shell-v60";
const SHELL_URLS = [
  "/manifest.webmanifest",
  "/static/icons/icon.svg",
  "/static/icons/icon-192.png",
  "/static/icons/icon-512.png",
];

self.addEventListener("install", (event) => {
  event.waitUntil(
    caches.open(CACHE_NAME).then((cache) => cache.addAll(SHELL_URLS)).catch(() => {})
  );
  self.skipWaiting();
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches.keys().then((keys) =>
      // Keep the shared-photo hand-off cache: a photo shared just before an update must survive.
      Promise.all(keys.filter((k) => k !== CACHE_NAME && k !== "framehub-shared-photo").map((k) => caches.delete(k)))
    )
  );
  self.clients.claim();
});

self.addEventListener("fetch", (event) => {
  const url = new URL(event.request.url);

  // Never intercept cross-origin requests (e.g. Google profile avatars, fonts, CDN scripts)
  if (url.origin !== self.location.origin) {
    return;
  }

  // Intercept Android Web Share Target POST and stash shared image for the app page
  if (event.request.method === "POST" && url.searchParams.get("shared") === "1") {
    event.respondWith(
      (async () => {
        try {
          const formData = await event.request.formData();
          const photo = formData.get("photo");
          if (photo && photo.size > 0) {
            const cache = await caches.open("framehub-shared-photo");
            await cache.put(
              "/__shared_photo__",
              new Response(photo, {
                headers: {
                  "Content-Type": photo.type || "image/jpeg",
                  "X-Shared-Name": encodeURIComponent(photo.name || "shared.jpg"),
                },
              })
            );
          }
        } catch (_) {}
        return Response.redirect("/?shared_ready=1", 303);
      })()
    );
    return;
  }

  // Never cache authenticated API or private media responses
  if (url.pathname.startsWith("/api/") || url.pathname.startsWith("/media/")) {
    return;
  }

  // Network-first for HTML/CSS/JS so updates roll out instantly
  event.respondWith(
    fetch(event.request).catch(() => caches.match(event.request))
  );
});

// ---------- Push notifications ----------
self.addEventListener("push", (event) => {
  let data = {};
  try {
    data = event.data ? event.data.json() : {};
  } catch (_) {}
  const title = data.title || "FrameHub";
  event.waitUntil(
    self.registration.showNotification(title, {
      body: data.body || "",
      icon: "/static/icons/icon-192.png",
      badge: "/static/icons/badge-96.png",
      tag: data.tag || "framehub",
      renotify: Boolean(data.tag),
      data: { url: typeof data.url === "string" && data.url.startsWith("/") ? data.url : "/" },
    })
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const url = new URL(event.notification.data?.url || "/", self.location.origin).href;
  event.waitUntil(
    (async () => {
      const wins = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
      const app = wins.find((w) => new URL(w.url).origin === self.location.origin);
      if (app) {
        await app.focus();
        app.postMessage({ type: "framehub-open", url });
        return;
      }
      await self.clients.openWindow(url);
    })()
  );
});
