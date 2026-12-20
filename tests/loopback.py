"""HTTP test server for numeric loopback addresses, without reverse DNS."""
import http.server
import socketserver


class ThreadingHTTPServer(http.server.ThreadingHTTPServer):
    def server_bind(self):
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]
