const form = document.querySelector("form");
const button = form.querySelector("button");
const status = document.querySelector("[role=status]");
form.addEventListener("submit", async (event) => {
  event.preventDefault();
  button.disabled = true;
  button.textContent = "Waiting for signature…";
  status.textContent = "";
  status.classList.remove("operator-login__alert");
  try {
    if (!window.nostr?.signEvent) throw new Error("Open this page with a Nostr browser signer to continue.");
    const result = await fetch("/api/v1/membership/challenge", { method: "POST" });
    if (!result.ok) throw new Error("Could not obtain a signing challenge.");
    const challenge = await result.json();
    const signed = await window.nostr.signEvent({
      kind: challenge.kind,
      created_at: Math.floor(Date.now() / 1000),
      tags: [["relay", challenge.relay], ["challenge", challenge.challenge], ["purpose", challenge.purpose]],
      content: "",
    });
    button.textContent = "Sending request…";
    const response = await fetch("/api/v1/membership", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ event: signed, display_name: form.elements.name.value.trim(), invite: form.elements.invite.value.trim().toLowerCase() || null }),
    });
    const data = await response.json();
    if (!response.ok) throw new Error(data.error?.message ?? "Could not submit your request.");
    status.textContent = "Your membership request is pending review.";
    form.reset();
  } catch (error) {
    status.classList.add("operator-login__alert");
    status.textContent = error instanceof Error ? error.message : "Could not submit your request.";
  } finally {
    button.disabled = false;
    button.textContent = "Sign and send request";
  }
});
