const { createServer } = require("node:http")
const { Server } = require("socket.io")

const http = createServer()
const io = new Server(http, {
  path: "/probe-socket",
  cors: { origin: process.env.VITE_BASE_URL, credentials: true },
  allowEIO3: true, // Socket.IO v2 uses Engine.IO v3.
})

let disconnected = 0
io.on("connection", (socket) => {
  const protocol = socket.conn.protocol
  socket.emit("ready_from_server", `engine-${protocol}-ready`)
  socket.on("probe", (message, acknowledge) => {
    const payload = JSON.parse(message)
    acknowledge(`ack-${payload.client}`)
    socket.emit("server_echo", { received: payload })
  })
  socket.on("disconnect", (reason) => {
    console.log(protocol, reason)
    if (++disconnected === 3) io.close()
  })
})

http.listen(0, "127.0.0.1", () => console.log(http.address().port))
