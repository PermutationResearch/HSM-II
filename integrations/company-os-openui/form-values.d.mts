export interface FormField {name:string;label:string;type:'text'|'textarea'|'number'|'select'|'checkbox';initialValue?:string|number|boolean;required?:boolean;options?:string[];min?:number;max?:number;}
export interface FormProps {id:string;title:string;fields:FormField[];submitLabel:string;}
export function validateFormValues(form:FormField[]|FormProps,values:unknown,options?:{partial?:boolean}):Record<string,string|number|boolean>;
export function initialFormValues(fields:FormField[]):Record<string,string|number|boolean>;
export function parseFormProps(value:Record<string,unknown>):FormProps;
