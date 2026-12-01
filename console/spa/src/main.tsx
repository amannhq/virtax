import { StrictMode, Suspense, lazy } from "react";
import { createRoot } from "react-dom/client";
import "./index.css";
import { showIcon } from "./ui/logo";
import { installScrollbars } from "./ui/scrollbars";

const Console = lazy(() => import("./console/page").then((module) => ({ default: module.Console })));
const Gallery = import.meta.env.DEV ? lazy(() => import("./gallery/gallery").then((module) => ({ default: module.Gallery }))) : null;

const root = document.getElementById("root");

if (root) {
  installScrollbars();
  showIcon();
  createRoot(root).render(
    <StrictMode>
      <Suspense>{Gallery && location.pathname === "/kit" ? <Gallery /> : <Console />}</Suspense>
    </StrictMode>,
  );
}
