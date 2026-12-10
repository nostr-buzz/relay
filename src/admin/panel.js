const api = "/api/v1/admin";
const login = document.querySelector("#login");
const workspace = document.querySelector("#workspace");
const content = document.querySelector("#content");
const feedback = document.querySelector("#feedback");
const loginForm = document.querySelector("#login-form");
const loginError = document.querySelector("#login-error");
const scopes = ["users:read", "users:write", "tokens:manage", "settings:read", "settings:write", "statistics:read", "audit:read", "events:read", "events:delete"];
let refresh;
let viewVersion = 0;

function element(type, text) {
  const node = document.createElement(type);
  if (text !== undefined) node.textContent = String(text);
  return node;
}

function say(text) {
  feedback.textContent = text;
  feedback.hidden = false;
}

function report(error) {
  say(error.message);
  if (error.status === 401) signIn();
}

async function request(path, method = "GET", data) {
  const options = { method, credentials: "same-origin" };
  if (data !== undefined) {
    options.headers = { "Content-Type": "application/json" };
    options.body = JSON.stringify(data);
  }
  const response = await fetch(path, options);
  const result = await response.json();
  if (!response.ok) throw Object.assign(new Error(result.error?.message ?? "Request failed"), { status: response.status });
  return result;
}

function signIn() {
  clearInterval(refresh);
  viewVersion++;
  workspace.hidden = true;
  content.replaceChildren();
  login.hidden = false;
}

loginForm.addEventListener("submit", async (event) => {
  event.preventDefault();
  const button = loginForm.querySelector("button");
  loginError.hidden = true;
  button.disabled = true;
  button.textContent = "Signing in…";
  try {
    await request("/admin/session", "POST", {
      secret: loginForm.elements.secret.value,
      totp: loginForm.elements.namedItem("totp")?.value,
    });
    feedback.hidden = true;
    await render();
  } catch (error) {
    loginError.hidden = false;
    loginError.textContent = error.status === 401
      ? "Sign-in failed. Check the credential and authenticator code, if required."
      : error.message;
  } finally {
    loginForm.reset();
    button.disabled = false;
    button.textContent = "Sign in";
  }
});

document.querySelector("#logout").addEventListener("click", async () => {
  try {
    await request("/admin/session", "DELETE");
    feedback.hidden = true;
    signIn();
  } catch (error) {
    report(error);
  }
});

function section() {
  const node = element("section");
  node.className = "card";
  return node;
}

function labeled(text, input) {
  const node = element("label", text);
  node.append(input);
  return node;
}

function action(text, onClick, secondary = false) {
  const node = element("button", text);
  node.type = "button";
  if (secondary) node.className = "secondary";
  node.addEventListener("click", async () => {
    node.disabled = true;
    try { await onClick(); } catch (error) { report(error); }
    finally { node.disabled = false; }
  });
  return node;
}

function table(columns, rows, emptyMessage) {
  const wrapper = section();
  wrapper.classList.add("table-wrap");
  if (rows.length === 0) { wrapper.append(element("p", emptyMessage)); return wrapper; }
  const table = element("table");
  const head = table.createTHead().insertRow();
  for (const label of columns) {
    const th = element("th", label);
    th.scope = "col";
    head.append(th);
  }
  const body = table.createTBody();
  for (const values of rows) {
    const row = body.insertRow();
    for (const value of values) row.insertCell().append(value instanceof Node ? value : element("span", value));
  }
  wrapper.append(table);
  return wrapper;
}

async function paginate(target, endpoint, draw, offset = 0) {
  const limit = 25;
  const result = await request(`${api}/${endpoint}?limit=${limit}&offset=${offset}`);
  const pager = element("div");
  pager.className = "pager";
  if (offset > 0) pager.append(action("Previous", () => paginate(target, endpoint, draw, offset - limit), true));
  if (result.items.length === limit) pager.append(action("Next", () => paginate(target, endpoint, draw, offset + limit), true));
  target.replaceChildren(draw(result.items), pager);
}

function memberActions(member, requests) {
  const controls = element("div");
  const change = (label, endpoint) => action(label, async () => {
    if (!confirm(`${label} ${member.display_name || member.pubkey}?`)) return;
    await request(`${api}/${endpoint}`, "POST");
    say("Membership updated.");
    await render();
  }, true);
  const key = encodeURIComponent(member.pubkey);
  if (requests) controls.append(change("Approve", `membership-requests/${key}/approve`), change("Reject", `membership-requests/${key}/reject`));
  else if (["active", "suspended", "pending"].includes(member.status)) {
    if (member.status === "active") controls.append(change("Suspend", `users/${key}/suspend`));
    else controls.append(change("Activate", `users/${key}/activate`));
    controls.append(change("Block", `users/${key}/block`));
  }
  return controls;
}

function createMember(target) {
  const sectionNode = section();
  const form = element("form");
  const key = element("input");
  key.required = true;
  key.maxLength = 64;
  const name = element("input");
  name.maxLength = 120;
  const submit = element("button", "Register member");
  form.append(labeled("Nostr public key", key), labeled("Display name", name), submit);
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    submit.disabled = true;
    try {
      await request(`${api}/users`, "POST", { pubkey: key.value, display_name: name.value });
      say("Member registered. Activate the membership to grant publishing access.");
      await render();
    } catch (error) { report(error); }
    finally { submit.disabled = false; }
  });
  sectionNode.append(form);
  target.append(sectionNode);
}

async function dashboard(target, version) {
  const draw = async () => {
    const data = await request(`${api}/statistics`);
    const list = element("dl");
    list.className = "metrics";
    for (const [label, value] of [
      ["Registered members", data.registered_users], ["Active members", data.users.active ?? 0],
      ["Pending requests", data.users.pending ?? 0], ["Connected clients", data.connections],
      ["Active subscriptions", data.subscriptions], ["Stored events", data.stored_events],
      ["Events accepted", data.events_accepted], ["Event database (bytes)", data.event_database_bytes],
      ["Events rejected", data.events_rejected], ["Query errors", data.query_errors], ["Uptime (seconds)", data.uptime_seconds],
    ]) {
      const card = section();
      card.append(element("dt", label), element("dd", Number(value).toLocaleString("en")));
      card.classList.add("metric");
      list.append(card);
    }
    target.replaceChildren(list);
  };
  await draw();
  if (version === viewVersion) refresh = setInterval(() => draw().catch(report), 10_000);
}

async function events(target) {
  const filters = section();
  const form = element("form");
  const author = element("input");
  author.maxLength = 64;
  const kind = element("input");
  kind.type = "number";
  kind.min = 0;
  kind.max = 65535;
  const since = element("input");
  since.type = "date";
  const until = element("input");
  until.type = "date";
  const list = element("div");
  const detail = section();
  detail.hidden = true;
  const submit = element("button", "Find events");
  form.append(labeled("Author public key", author), labeled("Event kind", kind), labeled("From", since), labeled("Through", until), submit);
  filters.append(form);
  target.append(filters, list, detail);
  const refresh = async () => {
    const fields = new URLSearchParams({ limit: "50" });
    if (author.value.trim()) fields.set("author", author.value.trim());
    if (kind.value !== "") fields.set("kind", kind.value);
    if (since.value) fields.set("since", Math.floor(new Date(since.value).valueOf() / 1000));
    if (until.value) fields.set("until", Math.floor(new Date(until.value).valueOf() / 1000) + 86399);
    const result = await request(`${api}/events?${fields}`);
    list.replaceChildren(table(["Event ID", "Kind", "Created", "Actions"], result.items.map((event) => {
      const controls = element("div");
      controls.append(action("Inspect", async () => {
        const full = await request(`${api}/events/${event.id}`);
        const pre = element("pre", JSON.stringify(full, null, 2));
        detail.hidden = false;
        detail.replaceChildren(element("h2", "Signed event"), pre);
      }, true));
      controls.append(action("Remove", async () => {
        const reason = prompt("Enter the moderation reason for removing this event.");
        if (!reason?.trim() || !confirm("Remove this event from the relay?")) return;
        const job = await request(`${api}/events/${event.id}`, "DELETE", { reason });
        detail.hidden = true;
        say(`Removal queued as job ${job.job_id}.`);
        await refresh();
      }, true));
      return [event.id, event.kind, new Date(event.created_at * 1000).toLocaleString(), controls];
    }), "No matching events."));
  };
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    submit.disabled = true;
    try { await refresh(); } catch (error) { report(error); }
    finally { submit.disabled = false; }
  });
  await refresh();
}

async function invitations(target) {
  const card = section();
  const form = element("form");
  const publicKey = element("input");
  publicKey.maxLength = 64;
  const lifetime = element("input");
  lifetime.type = "number";
  lifetime.min = 1;
  lifetime.max = 720;
  lifetime.value = 72;
  const submit = element("button", "Create invitation");
  const output = element("output");
  const list = element("div");
  const refresh = () => paginate(list, "invitations", (items) => table(["Public key", "Expires", "Status", "Actions"], items.map((invite) => {
    const state = invite.revoked_at ? "Revoked" : invite.used_at ? "Used" : invite.expires_at <= Date.now() / 1000 ? "Expired" : "Open";
    const revoke = state === "Open" ? action("Revoke", async () => {
      if (!confirm("Revoke this invitation?")) return;
      await request(`${api}/invitations/${invite.id}`, "DELETE");
      await refresh();
    }, true) : "";
    return [invite.pubkey || "Any applicant", new Date(invite.expires_at * 1000).toLocaleString(), state, revoke];
  }), "No invitations."));
  form.append(labeled("Bind to public key (optional)", publicKey), labeled("Expires in hours", lifetime), submit, output);
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    submit.disabled = true;
    try {
      const invite = await request(`${api}/invitations`, "POST", { pubkey: publicKey.value.trim() || null, ttl_seconds: 3600 * Number(lifetime.value) });
      output.replaceChildren(element("p", "Copy this one-time invitation code."), element("code", invite.code));
      await refresh();
    } catch (error) { report(error); }
    finally { submit.disabled = false; }
  });
  card.append(form);
  target.append(card, list);
  await refresh();
}

async function tokens(target) {
  const sectionNode = section();
  const form = element("form");
  const label = element("input");
  label.required = true;
  label.maxLength = 120;
  form.append(labeled("Token name", label));
  const choices = element("fieldset");
  choices.append(element("legend", "Scopes"));
  const boxes = scopes.map((scope) => {
    const box = element("input");
    box.type = "checkbox";
    box.value = scope;
    const item = element("label");
    item.append(box, element("span", scope));
    choices.append(item);
    return box;
  });
  const submit = element("button", "Create 30-day token");
  const output = element("output");
  form.append(choices, submit, output);
  const listing = element("div");
  const show = (secret) => {
    output.replaceChildren(element("p", "Copy the token now. It is shown once."), element("code", secret));
  };
  const list = () => paginate(listing, "api-tokens", (items) => table(["Name", "Expires", "Actions"], items.map((token) => {
    const operations = element("div");
    if (token.revoked_at === null && token.expires_at > Date.now() / 1000) {
      for (const type of ["rotate", "revoke"]) operations.append(action(type === "rotate" ? "Rotate" : "Revoke", async () => {
        if (!confirm(`${type} ${token.label}?`)) return;
        const result = await request(`${api}/api-tokens/${token.id}/${type}`, "POST");
        if (result.token) show(result.token);
        await list();
      }, true));
    }
    return [token.label, new Date(token.expires_at * 1000).toLocaleString(), operations];
  }), "No API tokens."));
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    submit.disabled = true;
    try {
      const result = await request(`${api}/api-tokens`, "POST", { label: label.value, scopes: boxes.filter((box) => box.checked).map((box) => box.value), ttl_seconds: 2592000 });
      show(result.token);
      await list();
    } catch (error) { report(error); }
    finally { submit.disabled = false; }
  });
  sectionNode.append(form);
  target.append(sectionNode, listing);
  await list();
}

async function settings(target) {
  const [current, limits, retention] = await Promise.all([
    request(`${api}/settings`), request(`${api}/rate-limits`), request(`${api}/retention`),
  ]);
  const card = section();
  const form = element("form");
  const mode = element("select");
  for (const [value, label] of [["hybrid", "Hybrid"], ["private", "Private"], ["public", "Public"]]) {
    const option = element("option", label);
    option.value = value;
    mode.append(option);
  }
  mode.value = current.mode;
  const submit = element("button", "Save access mode");
  const registration = element("input");
  registration.type = "checkbox";
  registration.checked = current.registration_open;
  form.append(labeled("Access mode", mode), labeled("Accept public membership requests", registration));
  const profile = {};
  for (const [field, label, maxLength] of [
    ["name", "Relay name", 120], ["description", "Description", 4096], ["contact", "Contact", 300],
    ["operator", "Operator public key", 64], ["icon", "Icon URL", 1024], ["banner", "Banner URL", 1024],
  ]) {
    const input = element(field === "description" ? "textarea" : "input");
    input.maxLength = maxLength;
    input.value = current.profile?.[field] ?? "";
    if (field === "icon" || field === "banner") input.type = "url";
    profile[field] = input;
    form.append(labeled(label, input));
  }
  form.append(submit);
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (!confirm(`Apply ${mode.value} relay access?`)) return;
    submit.disabled = true;
    try {
      await request(`${api}/settings`, "PUT", {
        mode: mode.value, registration_open: registration.checked,
        profile: Object.fromEntries(Object.entries(profile).map(([key, input]) => [key, input.value.trim() || null])),
      });
      say("Relay access mode saved.");
    } catch (error) { report(error); }
    finally { submit.disabled = false; }
  });
  card.append(form);
  target.append(card, limitSettings(limits), retentionSettings(retention));
}

function limitSettings(limits) {
  const card = section();
  const form = element("form");
  const fields = [
    ["events_per_minute", "Events per minute per author"],
    ["events_per_hour", "Events per hour per author"],
    ["events_per_day", "Events per day per author"],
    ["max_event_bytes", "Maximum event bytes"],
    ["connections_per_ip", "Connections per transport address"],
    ["requests_per_minute", "Requests per minute per transport address and authenticated key"],
  ];
  for (const [name, label] of fields) {
    const input = element("input");
    input.name = name;
    input.type = "number";
    input.min = 0;
    input.max = 4294967295;
    input.value = limits[name] ?? "";
    form.append(labeled(label, input));
  }
  const submit = element("button", "Save rate limits");
  form.append(submit);
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const data = new FormData(form);
    submit.disabled = true;
    try {
      await request(`${api}/rate-limits`, "PUT", Object.fromEntries(fields.map(([name]) => [name, data.get(name) === "" ? null : Number(data.get(name))])));
      say("Rate limits saved.");
    } catch (error) { report(error); }
    finally { submit.disabled = false; }
  });
  card.append(element("h2", "Rate limits"), form);
  return card;
}

function retentionSettings(current) {
  const card = section();
  const form = element("form");
  const days = element("input");
  days.type = "number";
  days.min = 1;
  days.max = 3650;
  days.value = current.policy?.days ?? "";
  const kinds = element("input");
  kinds.value = current.policy?.kinds.join(", ") ?? "";
  const submit = element("button", "Save retention policy");
  form.append(labeled("Days to retain", days), labeled("Event kinds, separated by commas", kinds), submit);
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const active = Boolean(days.value || kinds.value.trim());
    if (active && (!days.value || !/^\d+(\s*,\s*\d+)*$/.test(kinds.value.trim()))) {
      return say("Enter the retention period and numeric event kinds.");
    }
    if (active && !confirm("Automatically remove older events of the selected kinds?")) return;
    submit.disabled = true;
    try {
      await request(`${api}/retention`, "PUT", active ? { days: Number(days.value), kinds: kinds.value.split(",").map(Number) } : null);
      say(active ? "Retention policy saved." : "Retention policy disabled.");
    } catch (error) { report(error); }
    finally { submit.disabled = false; }
  });
  card.append(element("h2", "Retention"),
    element("p", "Leave both fields empty to disable scheduled removal."), form);
  return card;
}

async function reports(target) {
  const { items } = await request(`${api}/reports?limit=100`);
  target.append(table(["Report", "Author", "Review", "Actions"], items.map((item) => {
    const actions = element("div");
    const detail = element("details");
    detail.append(element("summary", item.id), element("pre", JSON.stringify(item, null, 2)));
    for (const [label, status] of [["Dismiss", "dismissed"], ["Mark actioned", "actioned"]]) {
      const button = element("button", label);
      button.type = "button";
      button.addEventListener("click", async () => {
        const reason = prompt("Enter the reason for this moderation decision.");
        if (!reason?.trim()) return;
        try {
          await request(`${api}/reports/${encodeURIComponent(item.id)}`, "PUT", { status, reason });
          await render();
          say("Moderation decision saved.");
        } catch (error) { report(error); }
      });
      actions.append(button);
    }
    return [detail, item.pubkey, item.review.status, actions];
  }), "No relay reports found."));
}

async function render() {
  const version = ++viewVersion;
  clearInterval(refresh);
  const pages = { dashboard: "Dashboard", users: "Members", events: "Events", reports: "Reports", invitations: "Invitations", requests: "Membership requests", tokens: "API tokens", settings: "Relay settings", audit: "Audit log" };
  const route = location.hash.slice(1);
  const page = Object.hasOwn(pages, route) ? route : "dashboard";
  const target = element("div");
  try {
    if (workspace.hidden) await request(`${api}/system/info`);
    if (version !== viewVersion) return;
    login.hidden = true;
    workspace.hidden = false;
    for (const link of workspace.querySelectorAll("nav a")) {
      if (link.hash === `#${page}`) link.setAttribute("aria-current", "page");
      else link.removeAttribute("aria-current");
    }
    content.replaceChildren(element("h1", pages[page]), target);
    target.textContent = "Loading…";
    if (page === "dashboard") await dashboard(target, version);
    else {
      target.replaceChildren();
      if (page === "settings") await settings(target);
      if (page === "tokens") await tokens(target);
      if (page === "events") await events(target);
      if (page === "reports") await reports(target);
      if (page === "invitations") await invitations(target);
      if (page === "audit") await paginate(target, "audit-logs", (items) => table(
        ["Time", "Operation", "Target", "HTTP status", "Request ID"],
        items.map((item) => [new Date(item.timestamp * 1000).toLocaleString(), item.operation, item.target, item.status, item.request_id]), "No audit records."));
      if (page === "users" || page === "requests") {
        const requests = page === "requests";
        if (!requests) createMember(target);
        const list = element("div");
        target.append(list);
        await paginate(list, requests ? "membership-requests" : "users", (items) => table(
          ["Member", "Public key", "Status", "Actions"],
          items.map((member) => [member.display_name || "—", member.pubkey, member.status, memberActions(member, requests)]), "No members found."));
      }
    }
  } catch (error) {
    if (version === viewVersion) {
      target.textContent = "This section could not be loaded.";
      if (error.status === 401) signIn();
      else report(error);
    }
  }
}

window.addEventListener("hashchange", render);
render();
