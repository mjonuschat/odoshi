import { StrictMode } from "react"
import { createRoot } from "react-dom/client"

import "./index.css"
import { SettingsPage } from "@/settings-page"
import { StatusPage } from "@/status-page"

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    {location.pathname === "/settings" ? <SettingsPage /> : <StatusPage />}
  </StrictMode>
)
