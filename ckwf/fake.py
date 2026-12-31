import sys,http.server
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        open(sys.argv[1],'a').write(self.path+'\n')
        b=b'{"wolflite":"1","ok":true,"current":"0.4.1","available":null,"checked_at":0,"progress":null}'
        self.send_response(200);self.send_header('Content-Length',str(len(b)));self.end_headers();self.wfile.write(b)
http.server.ThreadingHTTPServer(('127.0.0.1',8090),H).serve_forever()
