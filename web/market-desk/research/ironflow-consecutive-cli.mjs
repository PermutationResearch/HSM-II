#!/usr/bin/env node
// Read a local intake and write a separate derived dataset to stdout.
import {readFile,stat} from 'node:fs/promises';
import {deriveConsecutiveFlow} from './ironflow-consecutive-features.mjs';

const [path,windowText,...extra]=process.argv.slice(2);
try{
 if(!path||!/^\d+(,\d+){0,7}$/.test(windowText||'')||extra.length)throw Error('Usage: node ironflow-consecutive-cli.mjs <dataset.json> <windows-in-minutes,comma-separated>');
 const info=await stat(path);if(!info.isFile()||info.size>32*1024*1024)throw Error('Choose a regular dataset no larger than 32 MiB');
 const result=deriveConsecutiveFlow(JSON.parse(await readFile(path,'utf8')),windowText.split(',').map(Number));process.stdout.write(JSON.stringify(result)+'\n');
}catch(error){console.error(`Ironflow consecutive features failed: ${error.message}`);process.exitCode=1;}
