'use strict'
const {Bridge, Accessory, HAPStorage, Service, Characteristic, Categories, uuid} = require('@homebridge/hap-nodejs')
const {execFile} = require('node:child_process')
const fs = require('node:fs')
const path = require('node:path')
const {randomInt, randomBytes} = require('node:crypto')

function identity(dir) {
  fs.mkdirSync(dir, {recursive:true, mode:0o700})
  const file = path.join(dir,'identity.json')
  if (!fs.existsSync(file)) {
    let n
    do { n = randomInt(10000000,100000000) } while (n%11111111===0 || [12345678,87654321].includes(n))
    const pincode = String(n).replace(/^(...)(..)(...)$/, '$1-$2-$3')
    const username = '02:' + randomBytes(5).toString('hex').match(/../g).join(':').toUpperCase()
    fs.writeFileSync(file, JSON.stringify({username,pincode}), {flag:'wx',mode:0o600})
  }
  return JSON.parse(fs.readFileSync(file))
}

function request(device, power) {
  const write = power !== undefined
  const args = device.kind === 'aircon'
    ? [write ? 'set' : 'status', device.ip, device.mac]
    : [write ? (power ? 'on' : 'off') : 'status',device.profile]
  return new Promise((resolve,reject) => {
    const child = execFile(device.binary,args,{timeout:10000},(error,stdout) => {
      if (error) return reject(new Error('Device unavailable'))
      try {
        const reply = JSON.parse(stdout)
        const value = (reply.state ?? reply.status).power
        if (!reply.ok || ![0,1,true,false].includes(value) || (write && Boolean(value)!==power))
          throw new Error('Unconfirmed power state')
        resolve(Boolean(value))
      } catch (e) { reject(e) }
    })
    child.stdin.on('error',reject)
    if (write && device.kind==='aircon') child.stdin.end(JSON.stringify({power:Number(power)}))
    else child.stdin.end()
  })
}

function create(devices,id,run=request) {
  if (!Array.isArray(devices) || !devices.length) throw new Error('No devices')
  const bridge = new Bridge('Domovoy',uuid.generate(id.username))
  for (const d of devices) {
    if (!['aircon','purifier'].includes(d.kind) || !d.name || !path.isAbsolute(d.binary))
      throw new Error('Expected an aircon or purifier with name and absolute binary path')
    const a = new Accessory(d.name,uuid.generate(id.username + '/' + d.name))
    let pending = Promise.resolve()
    function queue(value) {
      const job = pending.then(()=>run(d,value))
      pending = job.catch(()=>{})
      return job
    }
    a.addService(Service.Switch,d.name).getCharacteristic(Characteristic.On)
      .onGet(()=>queue()).onSet(async value=>{ await queue(Boolean(value)) })
    bridge.addBridgedAccessory(a)
  }
  return bridge
}
module.exports = {identity,create,request}
if (require.main === module) {
  process.umask(0o077)
  const [config,dir] = process.argv.slice(2)
  if (!dir || !process.stdout.isTTY) throw new Error('Run in a private terminal with CONFIG STATE_DIR')
  const devices = JSON.parse(fs.readFileSync(config))
  const id = identity(dir)
  HAPStorage.setCustomStoragePath(path.resolve(dir))
  const bridge = create(devices,id)
  bridge.publish({...id,category:Categories.BRIDGE,port:52164}).then(()=>{
    console.log('Apple Home → Add Accessory → More options → Domovoy',id.pincode)
  })
}
