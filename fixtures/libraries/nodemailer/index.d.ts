interface Options {
  host?: string; url?: string; pool?: boolean; jsonTransport?: boolean; streamTransport?: boolean; tls?: { rejectUnauthorized?: boolean };
}
interface Transport { sendMail(mail: { to: string; text: string }): Promise<unknown> }
export declare function createTransport(options: Options | string): Transport;
declare const nodemailer: { createTransport: typeof createTransport };
export default nodemailer;
