import { SettingsSheet } from "./components/SettingsSheet";
import { SpotlightCard } from "./components/SpotlightCard";

export function App() {
  const params = new URLSearchParams(window.location.search);
  const isSettings = params.get("window") === "settings";

  if (isSettings) {
    return <SettingsSheet />;
  }

  return (
    <main className="w-[390px] min-h-[132px] bg-transparent">
      <SpotlightCard />
    </main>
  );
}

export default App;
