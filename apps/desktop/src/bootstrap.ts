import { applyTheme, readTheme } from "./lib/theme";

// External module: no inline script is needed under the production CSP.
applyTheme(readTheme());
