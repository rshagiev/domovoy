'use strict';

const { execFile } = require('node:child_process');
const { existsSync } = require('node:fs');

const driver = '/opt/homebridge/local-devices/kn1012-aircon';
const enabled = '/opt/homebridge/local-devices/aircon-rust-enabled';

class RustAcApi {
  constructor(ip, mac) {
    this.ip = ip;
    this.mac = mac;
    this.queue = Promise.resolve();
    this.values = {};
    this.changes = new Map();
    this.state = new Proxy(this.values, {
      set: (target, field, value) => {
        target[field] = value;
        this.changes.set(field, value);
        return true;
      },
    });
  }

  request(action, changes) {
    const task = this.queue.then(() => new Promise((resolve, reject) => {
      const child = execFile(driver, [action, this.ip, this.mac], {
        timeout: 10500,
        maxBuffer: 8192,
      }, (error, stdout, stderr) => {
        if (error) {
          reject(new Error(stderr.trim() || 'Local air conditioner request failed'));
          return;
        }
        try {
          const response = JSON.parse(stdout);
          if (!response.ok || !response.state) throw new Error('Missing air conditioner state');
          Object.assign(this.values, response.state);
          resolve(true);
        } catch (failure) {
          reject(failure);
        }
      });
      child.stdin.on('error', () => {});
      child.stdin.end(changes ? JSON.stringify(changes) : undefined);
    }));
    this.queue = task.catch(() => {});
    return task;
  }

  async connect() {
    return this.update();
  }

  async update() {
    try {
      return await this.request('status');
    } catch {
      return false;
    }
  }

  async setState() {
    const changes = Object.fromEntries(this.changes);
    this.changes.clear();
    return this.request('set', changes);
  }

  async disconnect() {
    await this.queue;
  }
}

module.exports = existsSync(enabled)
  ? { BroadlinkAcApi: RustAcApi }
  : require('./broadlink-api.previous.js');
