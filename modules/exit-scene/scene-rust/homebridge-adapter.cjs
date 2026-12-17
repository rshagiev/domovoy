'use strict';

const { spawn } = require('node:child_process');
const { existsSync } = require('node:fs');
const { createInterface } = require('node:readline');

const base = '/opt/homebridge/exit-scene';
const driver = base + '/kn1012-exit-scene';
const enabled = base + '/scene-rust-enabled';
const plugin = 'homebridge-kn1012-exit-scene';
const name = 'KN1012ExitScene';

class ExitScene {
  constructor(log, config, api) {
    this.log = log;
    this.worker = undefined;
    this.next = 1;
    this.waiting = new Map();
    this.on = false;
    this.HapStatusError = api.hap.HapStatusError;
    this.failure = api.hap.HAPStatus.SERVICE_COMMUNICATION_FAILURE;
    const service = new api.hap.Service.Switch(config.name);
    this.control = service.getCharacteristic(api.hap.Characteristic.On);
    this.control.onGet(() => this.on).onSet(value => this.set(value));
    this.services = [service];
    api.on('shutdown', () => this.worker?.stdin.end());
  }

  getServices() { return this.services; }

  terminate(worker) {
    if (this.worker !== worker) return;
    this.worker = undefined;
    worker.kill();
    for (const { reject } of this.waiting.values()) reject(new this.HapStatusError(this.failure));
    this.waiting.clear();
    this.on = false;
    this.control.updateValue(false);
  }

  connect() {
    if (this.worker) return this.worker;
    const worker = spawn(driver, ['worker'], { stdio: ['pipe', 'pipe', 'pipe'] });
    this.worker = worker;
    worker.stdin.on('error', () => this.terminate(worker));
    worker.on('error', () => this.terminate(worker));
    worker.on('exit', () => this.terminate(worker));

    createInterface({ input: worker.stdout }).on('line', line => {
      if (worker !== this.worker) return;
      const match = /^(\d+) (on|off)$/.exec(line);
      if (!match) return;
      const [, id, state] = match;
      this.on = state === 'on';
      this.control.updateValue(this.on);
      const request = this.waiting.get(Number(id));
      this.waiting.delete(Number(id));
      request?.resolve();
    });
    createInterface({ input: worker.stderr }).on('line', line => this.log.info('%s', line));
    return worker;
  }

  async set(value) {
    if (!value && !this.worker) return;
    const worker = this.connect();
    const id = this.next;
    this.next = this.next === 0xffffffff ? 1 : this.next + 1;
    await new Promise((resolve, reject) => {
      const timeout = setTimeout(() => this.terminate(worker), 2000);
      this.waiting.set(id, {
        resolve: () => { clearTimeout(timeout); resolve(); },
        reject: error => { clearTimeout(timeout); reject(error); },
      });
      worker.stdin.write(`${id} ${value ? 'on' : 'off'}\n`);
    });
  }
}

module.exports = existsSync(enabled)
  ? api => api.registerAccessory(plugin, name, ExitScene)
  : require('./index.previous.cjs');
