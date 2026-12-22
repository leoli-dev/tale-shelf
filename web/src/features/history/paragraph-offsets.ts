export function paragraphs(text: string) {
 let offset=0;return text.split('\n').map(value=>{const result={text:value,start:offset};offset+=Array.from(value).length+1;return result;});
}
