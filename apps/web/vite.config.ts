import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

const serverPort = Number(process.env.BESEEM_PORT ?? 4317);

export default defineConfig({
  plugins: [react()],
  server: {
    port: 5173,
    strictPort: true,
    proxy: {
      "/ws": { target: `ws://127.0.0.1:${serverPort}`, ws: true },
    },
  },
});
