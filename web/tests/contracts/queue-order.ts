import type {paths} from '../../src/api/schema';
type Input=paths['/queue/order']['put']['requestBody']['content']['application/json'];
declare function order(input:Input):void;
order({job_ids:[]});
order({scope:'standalone',job_ids:[]});
order({scope:'units',job_ids:[],expected_order:'owned-version'});
// @ts-expect-error Units writes require their admitted ordering token.
order({scope:'units',job_ids:[]});
// @ts-expect-error A nullable token is never a valid units precondition.
order({scope:'units',job_ids:[],expected_order:null});
