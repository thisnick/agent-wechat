#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include "SKP_Silk_SDK_API.h"

/* Small explicit FFI boundary; the caller owns all buffers and validates packet
 * framing before decode. One supported profile: mono16kHz/20ms/complexity2 with
 * the bit rate pinned at the top of SILK's wideband range, so music and any other
 * non-speech input does not collapse into a 16 kbit/s smear.
 * Encoding accepts at most one 60-second note (960000 samples); keep this profile
 * aligned with BIT_RATE, FRAME_MS and MAX_SAMPLES in silk.rs. */
#define AW_SILK_BIT_RATE 40000
/* Over-hot input (RVC output often sits at full scale) makes the SILK analysis
 * window clip, which is heard as breakup rather than as loudness. Leave headroom
 * by scaling only the peaks that would otherwise exceed -1.5 dBFS. */
int aw_silk_encode(const int16_t *pcm,int samples,uint8_t *out,int capacity,int *length){
 if(!pcm||!out||!length||samples<1||samples>960000||capacity<10)return -1;
 int32_t state_size=0;if(SKP_Silk_SDK_Get_Encoder_Size(&state_size)||state_size<1||state_size>1048576)return -2;
 void *state=calloc(1,state_size);if(!state)return -3;
 SKP_SILK_SDK_EncControlStruct control;
 if(SKP_Silk_SDK_InitEncoder(state,&control)){free(state);return -4;}
 control.API_sampleRate=16000;control.maxInternalSampleRate=16000;control.packetSize=320;control.bitRate=AW_SILK_BIT_RATE;control.packetLossPercentage=0;control.complexity=2;control.useInBandFEC=0;control.useDTX=0;
 int32_t peak=0;for(int i=0;i<samples;i++){int v=pcm[i]<0?-pcm[i]:pcm[i];if(v>peak)peak=v;}
 int64_t gain=32768;if(peak>28000)gain=(int64_t)28000*32768/peak;
 out[0]=2;memcpy(out+1,"#!SILK_V3",9);int at=10;
 for(int pos=0;pos<samples;pos+=320){int16_t frame[320]={0};int n=samples-pos;if(n>320)n=320;for(int i=0;i<n;i++)frame[i]=(int16_t)(((int64_t)pcm[pos+i]*gain)>>15);uint8_t packet[1024];int16_t bytes=1024;int status=SKP_Silk_SDK_Encode(state,&control,frame,320,packet,&bytes);if(status||bytes<1||bytes>1024||capacity-at<2+bytes){free(state);return -5;}out[at++]=(uint8_t)bytes;out[at++]=(uint8_t)(bytes>>8);memcpy(out+at,packet,bytes);at+=bytes;}
 memset(state,0,state_size);free(state);*length=at;return 0;
}
int aw_silk_decode(const uint8_t *input,int length,int16_t *pcm,int capacity,int *samples){
 if(!input||!pcm||!samples||length<11||capacity<320)return -1;
 int at=0;
 if(length>=12&&!memcmp(input+1,"#!SILK_V3",9))at=10;
 else if(!memcmp(input,"#!SILK_V3",9))at=9;
 else return -1;
 int32_t state_size=0;if(SKP_Silk_SDK_Get_Decoder_Size(&state_size)||state_size<1||state_size>1048576)return -2;
 void *state=calloc(1,state_size);if(!state)return -3;if(SKP_Silk_SDK_InitDecoder(state)){free(state);return -4;}
 SKP_SILK_SDK_DecControlStruct control={0};control.API_sampleRate=16000;int total=0,packets=0;
 while(at<length){
  if(length-at<2){memset(state,0,state_size);free(state);return -5;}
  int16_t raw_len=(int16_t)((uint16_t)input[at]|((uint16_t)input[at+1]<<8));
  int bytes=(int)raw_len;
  at+=2;
  if(bytes<0)break;
  if(bytes>5120||bytes>length-at||++packets>15000){memset(state,0,state_size);free(state);return -6;}
  if(bytes==0){
   int16_t output[480];int16_t count=480;
   int status=SKP_Silk_SDK_Decode(state,&control,1,NULL,0,output,&count);
   if(status||count<1||count>480||count>capacity-total){memset(state,0,state_size);free(state);return -7;}
   memcpy(pcm+total,output,count*sizeof(int16_t));total+=count;
   continue;
  }
  int frames=0;
  do{
   int16_t output[480];int16_t count=480;
   int status=SKP_Silk_SDK_Decode(state,&control,0,input+at,bytes,output,&count);
   if(status||count<1||count>480||count>capacity-total||++frames>5){memset(state,0,state_size);free(state);return -7;}
   memcpy(pcm+total,output,count*sizeof(int16_t));total+=count;
  }while(control.moreInternalDecoderFrames);
  at+=bytes;
 }
 memset(state,0,state_size);free(state);
 if(total<1)return -8;
 *samples=total;return 0;
}

typedef struct {
 void *state;
 int32_t state_size;
 SKP_SILK_SDK_EncControlStruct control;
} aw_silk_enc_ctx;

typedef struct {
 void *state;
 int32_t state_size;
 SKP_SILK_SDK_DecControlStruct control;
} aw_silk_dec_ctx;

void *aw_silk_enc_new(int32_t bit_rate){
 if(bit_rate<5000||bit_rate>100000)return NULL;
 int32_t state_size=0;
 if(SKP_Silk_SDK_Get_Encoder_Size(&state_size)||state_size<1||state_size>1048576)return NULL;
 aw_silk_enc_ctx *ctx=(aw_silk_enc_ctx *)calloc(1,sizeof(*ctx));
 if(!ctx)return NULL;
 ctx->state=calloc(1,(size_t)state_size);
 if(!ctx->state){free(ctx);return NULL;}
 ctx->state_size=state_size;
 if(SKP_Silk_SDK_InitEncoder(ctx->state,&ctx->control)){
  memset(ctx->state,0,(size_t)state_size);free(ctx->state);free(ctx);return NULL;
 }
 ctx->control.API_sampleRate=16000;
 ctx->control.maxInternalSampleRate=16000;
 ctx->control.packetSize=320;
 ctx->control.bitRate=bit_rate;
 ctx->control.packetLossPercentage=0;
 ctx->control.complexity=2;
 ctx->control.useInBandFEC=0;
 ctx->control.useDTX=0;
 return ctx;
}

int aw_silk_enc_encode(void *ptr,const int16_t *pcm,int samples,uint8_t *out,int capacity,int *out_len){
 aw_silk_enc_ctx *ctx=(aw_silk_enc_ctx *)ptr;
 if(!ctx||!ctx->state||!pcm||!out||!out_len||samples!=320||capacity<1||capacity>1024)return -1;
 int16_t bytes=(int16_t)capacity;
 int status=SKP_Silk_SDK_Encode(ctx->state,&ctx->control,pcm,320,out,&bytes);
 if(status||bytes<1||bytes>capacity)return -2;
 *out_len=(int)bytes;
 return 0;
}

void aw_silk_enc_free(void *ptr){
 aw_silk_enc_ctx *ctx=(aw_silk_enc_ctx *)ptr;
 if(!ctx)return;
 if(ctx->state){memset(ctx->state,0,(size_t)ctx->state_size);free(ctx->state);}
 memset(ctx,0,sizeof(*ctx));
 free(ctx);
}

void *aw_silk_dec_new(void){
 int32_t state_size=0;
 if(SKP_Silk_SDK_Get_Decoder_Size(&state_size)||state_size<1||state_size>1048576)return NULL;
 aw_silk_dec_ctx *ctx=(aw_silk_dec_ctx *)calloc(1,sizeof(*ctx));
 if(!ctx)return NULL;
 ctx->state=calloc(1,(size_t)state_size);
 if(!ctx->state){free(ctx);return NULL;}
 ctx->state_size=state_size;
 if(SKP_Silk_SDK_InitDecoder(ctx->state)){
  memset(ctx->state,0,(size_t)state_size);free(ctx->state);free(ctx);return NULL;
 }
 ctx->control.API_sampleRate=16000;
 return ctx;
}

int aw_silk_dec_decode(void *ptr,const uint8_t *input,int length,int16_t *pcm,int capacity,int *samples){
 aw_silk_dec_ctx *ctx=(aw_silk_dec_ctx *)ptr;
 /* Cap length at 1020 (MAX_ARITHM_BYTES - 4) and copy into a zero-padded
  * 1024-byte scratch buffer so SKP_Silk_range_dec_init (which always reads
  * 4 bytes) and SKP_Silk_range_decoder (which offsets buffer by 4 bytes)
  * never over-read short or near-limit untrusted frames. */
 if(!ctx||!ctx->state||!pcm||!samples||length<0||length>1020||capacity<320)return -1;
 if(length>0&&!input)return -1;
 int total=0;
 if(length==0){
  int16_t output[480];int16_t count=480;
  int status=SKP_Silk_SDK_Decode(ctx->state,&ctx->control,1,NULL,0,output,&count);
  if(status||count<1||count>480||count>capacity)return -2;
  memcpy(pcm,output,(size_t)count*sizeof(int16_t));
  *samples=(int)count;
  return 0;
 }
 uint8_t padded[1024];
 memset(padded,0,sizeof(padded));
 memcpy(padded,input,(size_t)length);
 int frames=0;
 do{
  int16_t output[480];int16_t count=480;
  int status=SKP_Silk_SDK_Decode(ctx->state,&ctx->control,0,padded,(int16_t)length,output,&count);
  if(status||count<1||count>480||count>capacity-total||++frames>5)return -2;
  memcpy(pcm+total,output,(size_t)count*sizeof(int16_t));
  total+=(int)count;
 }while(ctx->control.moreInternalDecoderFrames);
 *samples=total;
 return 0;
}

void aw_silk_dec_free(void *ptr){
 aw_silk_dec_ctx *ctx=(aw_silk_dec_ctx *)ptr;
 if(!ctx)return;
 if(ctx->state){memset(ctx->state,0,(size_t)ctx->state_size);free(ctx->state);}
 memset(ctx,0,sizeof(*ctx));
 free(ctx);
}
