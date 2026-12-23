import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach } from "vitest";
import { mockReactFlow } from "./reactFlow";

mockReactFlow();
afterEach(() => cleanup());
