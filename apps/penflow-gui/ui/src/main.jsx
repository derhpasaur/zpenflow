import React from "react";
import { createRoot } from "react-dom/client";
import ThemeShell from "./components/ThemeShell.jsx";
import "./styles/global.css";

createRoot(document.getElementById("root")).render(
    <React.StrictMode>
        <ThemeShell />
    </React.StrictMode>,
);
