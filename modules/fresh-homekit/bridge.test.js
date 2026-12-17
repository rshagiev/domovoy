const test = require('node:test')
const assert = require('node:assert/strict')
const {identity,create,request} = require('./bridge.cjs')
const {Service,Characteristic} = require('@homebridge/hap-nodejs')
const fs = require('node:fs')
test('persist a unique identity and exercise HAP against a fake driver',async t=>{
  const dir = fs.mkdtempSync(require('node:os').tmpdir() + '/domovoy-')
  t.after(()=>fs.rmSync(dir,{recursive:true}))
  const id = identity(dir)
  assert.deepEqual(identity(dir),id)
  assert.equal(fs.statSync(dir+'/identity.json').mode & 0o777,0o600)
  const d = {kind:'aircon',name:'Study',binary:dir+'/ac',ip:'localhost',mac:'test'}
  fs.writeFileSync(d.binary,'#!/bin/sh\nif [ "$1" = set ]; then read -r line; else line=\'{"power":0}\'; fi\necho "{\\"ok\\":true,\\"state\\":$line}"\n',{mode:0o700})
  const bridge = create([d],id)
  const ch = bridge.bridgedAccessories[0].getService(Service.Switch).getCharacteristic(Characteristic.On)
  assert.equal(await ch.handleGetRequest(),false)
  await ch.handleSetRequest(true)
  assert.equal(await request(d,true),true)
  await assert.rejects(request({...d,binary:'/usr/bin/false'},true))
  const purifier = {...d,kind:'purifier',binary:dir+'/purifier',profile:dir+'/profile'}
  fs.writeFileSync(purifier.binary,`#!/bin/sh
exec 0<&-
case "$1" in
on) echo '{"ok":true,"status":{"power":true}}' ;;
*) echo '{"ok":true,"status":{"power":false}}' ;;
esac
`,{mode:0o700})
  assert.equal(await request(purifier),false)
  assert.equal(await request(purifier,true),true)
  assert.equal(await request(purifier,false),false)
  await assert.rejects(request({...d,binary:purifier.binary},true),/Unconfirmed/)

})
