import type {components} from '../api/schema';

export const removalReasons:Record<components['schemas']['RemovalRequest']['reason'],string>={
 audio_missing:'音频文件缺失',
 decode_failed:'音频文件无法解码',
 audio_incomplete:'音频内容不完整',
 content_mismatch:'朗读与正文不符',
};
