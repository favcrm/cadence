import { createContext } from "react";

/** Presentation only. Never infer the recipient from a stored message. */
export const HomeViewerName = createContext<string | null>(null);
