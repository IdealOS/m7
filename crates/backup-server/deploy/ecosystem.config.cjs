// pm2 runs backup-server from this file, which tools/deploy-backup-server copies next
// to the binary on the server (DIR/ecosystem.config.cjs, the binary in DIR/bin):
//
//   pm2 startOrReload ecosystem.config.cjs     (what the deploy does)
//   pm2 logs backup-server
//
// It listens on localhost only; the web server in front ends TLS and forwards to it
// (docs/backup-server.md). Set BACKUP_SERVER_DATA, BACKUP_SERVER_LISTEN or
// BACKUP_SERVER_MAX_OBJECT in the environment pm2 starts with to change them.
const path = require('node:path')

const data = process.env.BACKUP_SERVER_DATA || path.join(__dirname, 'data')

module.exports = {
    apps: [
        {
            name: 'backup-server',
            script: path.join(__dirname, 'bin', 'backup-server'),
            interpreter: 'none', // a native binary, not a Node script
            args: [
                'serve',
                '--listen', process.env.BACKUP_SERVER_LISTEN || '127.0.0.1:8470',
                '--max-object', process.env.BACKUP_SERVER_MAX_OBJECT || '256M',
            ],
            cwd: __dirname,
            env: {
                BACKUP_SERVER_DATA: data,
                RUST_LOG: 'info',
            },
            exec_mode: 'fork', // one process: it keeps each vault's usage in memory
            instances: 1,
            autorestart: true,
            restart_delay: 2000,
            max_restarts: 20,
            min_uptime: '10s',
            // SIGINT, then up to 10 s for uploads in progress to finish (server.rs).
            kill_timeout: 15000,
            // It logs to standard error; one file for both streams.
            out_file: path.join(__dirname, 'logs', 'backup-server.log'),
            error_file: path.join(__dirname, 'logs', 'backup-server.log'),
            // Without this pm2 adds its process id to the name (backup-server-11.log).
            merge_logs: true,
            // No pm2 timestamps: the server stamps each line itself.
        },
    ],
}
