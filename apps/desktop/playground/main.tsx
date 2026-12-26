import { createRoot } from "react-dom/client";
import App from "../src/App";
import "../src/styles.css";
import "./playground.css";

// The desktop app itself. Only `invoke` is replaced, by SQLite in this page.
const root = document.getElementById("root")!;
const opened = new MutationObserver(() => {
  const sample = [...root.querySelectorAll("button")].find((b) =>
    b.textContent?.includes("Try it on a sample shop"),
  );
  if (!sample || sample.disabled) return;
  opened.disconnect();
  sample.click();
});
opened.observe(root, {
  childList: true,
  subtree: true,
  attributeFilter: ["disabled"],
});
createRoot(root).render(<App />);
