const assert=require('node:assert/strict');
async function media({page,id,records}){
 const endpoint=`https://gateway/api/v1/audio/${id}/file`,full=await page.request.get(endpoint),tag=full.headers().etag,size=Number(full.headers()['content-length']);assert.equal(full.status(),200);assert.equal(tag,`"${id}"`);
 const results=[];for(const [name,method,headers,status]of [
  ['full','GET',{},200],['range','GET',{Range:'bytes=0-99'},206],['suffix','GET',{Range:'bytes=-100'},206],['unsatisfiable','GET',{Range:`bytes=${size}-`},416],
  ['none-match','GET',{'If-None-Match':tag},304],['weak condition before range','GET',{'If-None-Match':`W/${tag}`,Range:`bytes=${size}-`},304],['condition nonmatch','GET',{'If-None-Match':'"other"',Range:'bytes=0-99'},206],
  ['if-range match','GET',{'If-Range':tag,Range:'bytes=0-99'},206],['if-range weak','GET',{'If-Range':`W/${tag}`,Range:'bytes=0-99'},200],['if-range combined','GET',{'If-Range':`${tag}, ${tag}`,Range:'bytes=0-99'},200],['if-range invalid','GET',{'If-Range':'invalid',Range:`bytes=${size}-`},200],
  ['head','HEAD',{},200],['head ignores range','HEAD',{Range:'bytes=0-99'},200],['head ignores invalid range','HEAD',{Range:`bytes=${size}-`},200],['head condition','HEAD',{'If-None-Match':tag,Range:`bytes=${size}-`},304],
 ]){const response=await page.request.fetch(endpoint,{method,headers}),h=response.headers(),bytes=(await response.body()).length;results.push({name,method,status:response.status(),headers:h,bytes});require('node:fs').writeFileSync(require('node:path').join(process.env.EVIDENCE_DIR,'media-wire.json'),JSON.stringify(results,null,2));assert.equal(response.status(),status,name);assert.equal(h.vary,'Cookie');if(status!==416){if(status!==304)assert.equal(h['content-type'],'audio/mpeg');assert.equal(h['cache-control'],'private, max-age=31536000, immutable');assert.equal(h.etag,tag);assert.equal(h['accept-ranges'],'bytes');if(method==='HEAD'||status===304){assert.equal(bytes,0);if(status!==304||h['content-length']!==undefined)assert.equal(Number(h['content-length']),size);}else assert.equal(bytes,Number(h['content-length']));}if(status!==206&&status!==416)assert.equal(h['content-range'],undefined);}
 records.push({step:'revision actual gateway media 200/206/304/416 and HEAD conditionals with Cookie variance',results});
}
module.exports={media};
