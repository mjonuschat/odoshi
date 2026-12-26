import { StrictMode } from "react"
import { createRoot } from "react-dom/client"

import "./index.css"
import { SettingsPage } from "@/settings-page"
import { StatusPage } from "@/status-page"
import { UpdatePage } from "@/update-page"

function Page() {
  switch (location.pathname) {
    case "/settings":
      return <SettingsPage />
    case "/update":
      return <UpdatePage />
    default:
      return <StatusPage />
  }
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Page />
  </StrictMode>
)
