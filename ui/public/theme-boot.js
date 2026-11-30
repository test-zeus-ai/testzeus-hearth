// Apply the saved theme before the first paint so the page does not flash.
try {
  var t = localStorage.getItem("hearth.theme");
  if (t === "light" || t === "dark") document.documentElement.setAttribute("data-theme", t);
} catch {
  // Storage blocked: follow the system theme.
}
